//! Preserve the integer owner until the UUID value has been independently
//! checked against the one-to-one identity table. All index definitions
//! remain attached to the original column throughout the change.
use super::{
    Dialect, Error, Kind, Result, Step, Table, Target, constraint, definition, digest, ident,
    validate_mysql_keys,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::data::migration::server) enum Phase {
    Detach,
    Convert,
    Attach,
}

pub(in crate::data::migration::server) struct Account {
    pub phase: Phase,
    pub column: String,
    pub proof: String,
    pub public: String,
    pub primary: Kind,
    #[cfg(feature = "mysql")]
    pub principal: String,
    #[cfg(feature = "mysql")]
    pub name: String,
    #[cfg(feature = "mysql")]
    pub nullable: bool,
    #[cfg(feature = "mysql")]
    pub position: usize,
}

pub(super) fn steps(
    dialect: Dialect,
    before: &Table,
    after: &Table,
    column: &str,
    original_name: Option<&String>,
) -> Result<Vec<Step>> {
    let source = before.column(column)?;
    let destination = after.column(column)?;
    let public = destination.target.as_deref().ok_or(Error::Internal)?;
    let name = original_name
        .cloned()
        .unwrap_or_else(|| constraint(&after.name, column));
    let proof = format!(
        "nuages_saved_{}",
        &digest(format!("{}.{}", after.name, column).as_bytes())[..24]
    );
    if before
        .columns
        .iter()
        .any(|f| f.name.eq_ignore_ascii_case(&proof))
    {
        return Err(Error::Schema(format!(
            "reserved account migration column {proof}"
        )));
    }
    let mysql = dialect == Dialect::MySql;
    if mysql {
        super::metadata::preserve_marker(before, source)?;
        validate_mysql_keys(after)?;
    }
    let table = ident(&after.name);
    let field = ident(column);
    let saved = ident(&proof);
    let fk = ident(&name);
    let primary = after.column("id")?.kind;
    #[cfg(feature = "mysql")]
    let principal = source.target.as_ref().ok_or(Error::Internal)?;
    let target = |phase| {
        Target::Account(Box::new(Account {
            phase,
            column: column.into(),
            public: public.into(),
            proof: proof.clone(),
            primary,
            #[cfg(feature = "mysql")]
            principal: principal.clone(),
            #[cfg(feature = "mysql")]
            name: name.clone(),
            #[cfg(feature = "mysql")]
            nullable: destination.nullable,
            #[cfg(feature = "mysql")]
            position: after.columns.len() + 1,
        }))
    };
    let (final_type, check) = definition(dialect, after, destination)?;
    let start = if mysql {
        let old_type = definition(dialect, before, source)?.0;
        format!(
            "ALTER TABLE {table} DROP FOREIGN KEY {fk}, ADD COLUMN {saved} BIGINT, MODIFY COLUMN {old_type}"
        )
    } else {
        format!("ALTER TABLE {table} DROP CONSTRAINT {fk}, ADD COLUMN {saved} BIGINT")
    };
    let convert = if mysql {
        format!("ALTER TABLE {table} MODIFY COLUMN {final_type}")
    } else {
        format!(
            "ALTER TABLE {table} ALTER COLUMN {field} TYPE TEXT COLLATE \"C\" USING {field}::text"
        )
    };
    let finish = if mysql {
        format!("ALTER TABLE {table} MODIFY COLUMN {final_type}")
    } else {
        format!("ALTER TABLE {table} ADD {}", check.ok_or(Error::Internal)?)
    };
    let tail = format!(
        ", DROP COLUMN {saved}, ADD CONSTRAINT {fk} FOREIGN KEY ({field}) REFERENCES {} (id) ON DELETE RESTRICT",
        ident(public)
    );
    Ok(vec![
        Step::new(dialect, &after.name, target(Phase::Detach), &start, ""),
        Step::new(dialect, &after.name, target(Phase::Convert), &convert, ""),
        Step::new(dialect, &after.name, target(Phase::Attach), &finish, &tail),
    ])
}

impl Account {
    pub(super) fn copy(&self, table: &str, dialect: Dialect) -> Option<(String, String)> {
        let table = ident(table);
        let field = ident(&self.column);
        let saved = ident(&self.proof);
        let public = ident(&self.public);
        let (update, expected) = match self.phase {
            Phase::Detach => return None,
            Phase::Convert => (
                format!(
                    "UPDATE {table} SET {saved}={field} WHERE {saved} IS NULL AND {field} IS NOT NULL"
                ),
                format!("src.{saved}"),
            ),
            Phase::Attach => {
                // Never overwrite a non-matching UUID after an interrupted
                // apply. The only permitted source spelling is its own old id.
                let update = if dialect == Dialect::MySql {
                    format!(
                        "UPDATE {table} AS src JOIN {public} AS mapped ON mapped.principal_id=src.{saved} \
                        SET src.{field}=mapped.id WHERE src.{field}=CAST(src.{saved} AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_0900_bin"
                    )
                } else {
                    format!(
                        "UPDATE {table} AS src SET {field}=mapped.id FROM {public} AS mapped \
                        WHERE mapped.principal_id=src.{saved} AND src.{field}=src.{saved}::text"
                    )
                };
                (update, "mapped.id".into())
            }
        };
        let check = format!(
            "SELECT src.id FROM {table} AS src LEFT JOIN {public} AS mapped ON mapped.principal_id=src.{saved} \
            WHERE (src.{saved} IS NULL AND src.{field} IS NOT NULL) OR \
            (src.{saved} IS NOT NULL AND (mapped.id IS NULL OR src.{field} IS NULL OR src.{field}<>{expected})) LIMIT 1"
        );
        Some((update, check))
    }
}
