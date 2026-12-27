//! A physical rename must also update the names used by subsequent
//! constraint and index edits. Never recreate a populated server table.
use super::{
    BTreeMap, Dialect, Kind, Result, Step, Table, Target, column_definition, constraint, ident,
};
use crate::data::migration::Schema;

#[cfg(feature = "mysql")]
#[derive(Clone)]
pub(in crate::data::migration::server) struct Move {
    // First move the table, then rename its generated objects.
    pub rekey: bool,
    pub from: String,
    // Reverse mappings are used for catalog verification after implicit DDL.
    pub indexes: BTreeMap<String, String>,
    pub checks: BTreeMap<String, String>,
    pub auto_increment: bool,
}

pub(super) fn steps(
    dialect: Dialect,
    schema: &Schema,
    old: &Table,
    new: &Table,
    originals: &mut BTreeMap<(String, String), String>,
) -> Result<Vec<Step>> {
    let mut indexes = Vec::new();
    let mut constraints = Vec::new();
    let mut checks = Vec::new();
    for key in &new.indexes {
        indexes.push((old.index_name(key), new.index_name(key)));
    }
    for key in &new.conditional_unique {
        indexes.push((key.name(old), key.name(new)));
    }
    for key in &new.unique {
        let pair = (old.key_name("uq", key), new.key_name("uq", key));
        if dialect == Dialect::Postgres {
            constraints.push(pair);
        } else {
            indexes.push(pair);
        }
    }
    for rule in &new.checks {
        checks.push((
            rule.name(old),
            rule.name(new),
            rule.declaration(new, dialect),
        ));
    }
    let names = |key: &str| (constraint(&old.name, key), constraint(&new.name, key));
    for c in &new.columns {
        if let Some(check) = column_definition(dialect, new, c)?.1 {
            let (from, to) = if c.kind == Kind::UuidRef {
                names(&format!("{}.format", c.name))
            } else {
                names(&c.name)
            };
            checks.push((from, to, check));
        }
        if !c.kind.is_ref() {
            continue;
        }
        if dialect == Dialect::Postgres {
            constraints.push(names(&c.name));
        } else {
            // MySQL retains explicitly declared FK symbols across a table
            // rename. Only the backing index receives its new generated name.
            let key = (old.name.clone(), c.name.clone());
            let symbol = originals
                .remove(&key)
                .unwrap_or_else(|| constraint(&old.name, &c.name));
            originals.insert((new.name.clone(), c.name.clone()), symbol);
            if super::supporting_key(dialect, new, c, schema.scope_pair(new, c)?).is_none() {
                indexes.push(names(&c.name));
            }
        }
    }
    let table = ident(&new.name);
    let rename = format!("ALTER TABLE {} RENAME TO {table}", ident(&old.name));
    if dialect == Dialect::Postgres {
        let sql = std::iter::once(rename)
            .chain(
                constraints
                    .into_iter()
                    .chain(checks.into_iter().map(|(a, b, _)| (a, b)))
                    .map(|(a, b)| {
                        format!(
                            "ALTER TABLE {table} RENAME CONSTRAINT {} TO {}",
                            ident(&a),
                            ident(&b)
                        )
                    }),
            )
            .chain(
                indexes
                    .into_iter()
                    .map(|(a, b)| format!("ALTER INDEX {} RENAME TO {}", ident(&a), ident(&b))),
            );
        return Ok(sql
            .map(|s| Step::new(dialect, &new.name, Target::RenameObject, &s, ""))
            .collect());
    }
    #[cfg(feature = "mysql")]
    {
        // Combining RENAME and a CHECK replacement in one ALTER on
        // MySQL 8.4 can leave a visible inbound FK that permits DELETE.
        // Keep the native move and object changes separately recoverable.
        let mut changes = Vec::new();
        for (from, to) in &indexes {
            changes.push(format!("RENAME INDEX {} TO {}", ident(from), ident(to)));
        }
        for (from, _, declaration) in &checks {
            changes.push(format!("DROP CHECK {}, ADD {declaration}", ident(from)));
        }
        let metadata = Move {
            from: old.name.clone(),
            rekey: false,
            indexes: indexes.into_iter().map(|(a, b)| (b, a)).collect(),
            checks: checks.into_iter().map(|(a, b, _)| (b, a)).collect(),
            auto_increment: new.column("id")?.kind == Kind::Key,
        };
        let step = |sql, info| Step {
            sql,
            table: new.name.clone(),
            marker: String::new(),
            target: Target::Move(Box::new(info)),
        };
        let mut result = vec![step(
            format!("RENAME TABLE {} TO {table}", ident(&old.name)),
            metadata.clone(),
        )];
        if !changes.is_empty() {
            result.push(step(
                format!("ALTER TABLE {table} {}", changes.join(", ")),
                Move {
                    rekey: true,
                    ..metadata
                },
            ));
        }
        Ok(result)
    }
    #[cfg(not(feature = "mysql"))]
    Err(crate::Error::Internal)
}
