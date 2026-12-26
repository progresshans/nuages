//! Never generate CASCADE. All surviving model-level keys and checks are
//! unchanged by construction. InnoDB needs explicit removal of the column's
//! own constraint, underlying FK index and any column-level CHECK.
use super::{
    Dialect, ForeignNames, Result, Step, Table, Target, column_definition, constraint, ident,
};

pub(in crate::data::migration::server) struct DroppedColumn {
    pub name: String,
    #[cfg(feature = "mysql")]
    pub auto_increment: bool,
    #[cfg(feature = "mysql")]
    pub check: Option<String>,
    #[cfg(feature = "mysql")]
    pub foreign: Option<String>,
    #[cfg(feature = "mysql")]
    pub index: Option<String>,
    #[cfg(feature = "mysql")]
    pub unique: bool,
}

pub(super) fn table(table: &Table, names: &mut ForeignNames) -> Step {
    names.retain(|(owner, _), _| owner != &table.name);
    Step {
        sql: format!("DROP TABLE {}", ident(&table.name)),
        table: table.name.clone(),
        target: Target::DropTable,
        #[cfg(feature = "mysql")]
        marker: String::new(),
    }
}

pub(super) fn column(
    dialect: Dialect,
    table: &Table,
    name: &str,
    names: &mut ForeignNames,
) -> Result<Step> {
    let col = table.column(name)?;
    let generated = constraint(&table.name, name);
    let foreign = col.kind.is_ref().then(|| {
        names
            .remove(&(table.name.clone(), name.into()))
            .unwrap_or_else(|| generated.clone())
    });
    let check = column_definition(dialect, table, col)?
        .1
        .map(|_| generated.clone());
    let index = if col.kind.is_ref() {
        Some(generated)
    } else if col.unique {
        #[cfg(feature = "mysql")]
        if dialect == Dialect::MySql {
            super::super::mysql_keys::inline_name(table, table, name)?;
        }
        Some(name.to_owned())
    } else {
        None
    };
    let mut clauses = Vec::new();
    if dialect == Dialect::MySql {
        for (object, identifier) in [
            ("FOREIGN KEY", &foreign),
            ("INDEX", &index),
            ("CHECK", &check),
        ] {
            if let Some(id) = identifier {
                clauses.push(format!("DROP {object} {}", ident(id)));
            }
        }
    }
    clauses.push(format!("DROP COLUMN {}", ident(name)));
    Ok(Step {
        sql: format!("ALTER TABLE {} {}", ident(&table.name), clauses.join(", ")),
        table: table.name.clone(),
        target: Target::DropColumn(Box::new(DroppedColumn {
            name: name.into(),
            #[cfg(feature = "mysql")]
            auto_increment: table.column("id")?.kind == super::Kind::Key,
            #[cfg(feature = "mysql")]
            check,
            #[cfg(feature = "mysql")]
            foreign,
            #[cfg(feature = "mysql")]
            index,
            #[cfg(feature = "mysql")]
            unique: col.unique,
        })),
        #[cfg(feature = "mysql")]
        marker: String::new(),
    })
}
