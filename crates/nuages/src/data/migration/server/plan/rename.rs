//! A v3 rename preserves the definitions. The physical names of generated
//! indexes, CHECKs and constraints must still match later edits.
use super::{
    Dialect, Edit, Kind, Result, Step, Table, Target, column_definition, constraint, ident,
};
use crate::data::migration::Schema;

pub(super) fn steps(
    dialect: Dialect,
    schema: &Schema,
    before: &Table,
    after: &Table,
    from: &str,
    to: &str,
) -> Result<Vec<Step>> {
    let column = after.column(to)?;
    if dialect == Dialect::MySql {
        super::metadata::preserve_marker(after, column)?;
    }
    let (definition, check) = column_definition(dialect, after, column)?;
    let table = ident(&after.name);
    let old = ident(from);
    let new = ident(to);
    let mut indexes = Vec::new();
    let mut constraints = Vec::new();
    for (kind, groups) in [("ix", &before.indexes), ("uq", &before.unique)] {
        for group in groups {
            let Some(position) = group.iter().position(|name| name == from) else {
                continue;
            };
            let mut updated = group.clone();
            updated[position] = to.into();
            let names = (before.key_name(kind, group), after.key_name(kind, &updated));
            if kind == "uq" && dialect == Dialect::Postgres {
                constraints.push(names);
            } else {
                indexes.push(names);
            }
        }
    }
    let names = |suffix: &str| {
        (
            constraint(&after.name, &format!("{from}{suffix}")),
            constraint(&after.name, &format!("{to}{suffix}")),
        )
    };
    if dialect == Dialect::Postgres {
        // The server follows a column rename for both links and inline
        // UNIQUEs. Future inline edits already resolve by column identity.
        if column.kind.is_ref() {
            constraints.push(names(""));
        }
        if check.is_some() {
            constraints.push(names(if column.kind == Kind::UuidRef {
                ".format"
            } else {
                ""
            }));
        }
    } else {
        #[cfg(feature = "mysql")]
        if column.kind.is_ref() {
            if super::supporting_key(dialect, after, column, schema.scope_pair(after, column)?)
                .is_none()
            {
                indexes.push(names(""));
            }
        } else if column.unique {
            let name = |field| super::super::mysql_keys::inline_name(before, after, field);
            indexes.push((name(from)?, name(to)?));
        }
        #[cfg(not(feature = "mysql"))]
        let _ = schema;
    }
    let mut steps = Vec::new();
    let (head, tail) = if dialect == Dialect::Postgres {
        (
            format!("ALTER TABLE {table} RENAME COLUMN {old} TO {new}"),
            String::new(),
        )
    } else {
        // The existing UNIQUE follows the column. Repeating UNIQUE in a
        // CHANGE definition would add another constraint. Apply the marker,
        // replacement CHECK and index names in the same implicit commit.
        let (drop, mut tail) = match check {
            Some(check) => (
                format!("DROP CHECK {}, ", ident(&constraint(&after.name, from))),
                format!(", ADD {check}"),
            ),
            None => (String::new(), String::new()),
        };
        for (a, b) in &indexes {
            tail.push_str(&format!(", RENAME INDEX {} TO {}", ident(a), ident(b)));
        }
        (
            format!("ALTER TABLE {table} {drop}CHANGE COLUMN {old} {definition}"),
            tail,
        )
    };
    let target = Target::Transform {
        edit: Edit::Rename {
            from: from.to_owned(),
            to: to.to_owned(),
        },
        column: column.clone(),
        primary: after.column("id")?.kind,
        #[cfg(feature = "mysql")]
        renamed_indexes: if dialect == Dialect::MySql {
            std::mem::take(&mut indexes)
        } else {
            vec![]
        },
    };
    steps.push(Step::new(dialect, &after.name, target, &head, &tail));
    if dialect == Dialect::Postgres {
        for (a, b) in constraints {
            let sql = format!(
                "ALTER TABLE {table} RENAME CONSTRAINT {} TO {}",
                ident(&a),
                ident(&b)
            );
            steps.push(Step::new(dialect, &after.name, Target::Index(b), &sql, ""));
        }
        for (a, b) in indexes {
            let sql = format!("ALTER INDEX {} RENAME TO {}", ident(&a), ident(&b));
            steps.push(Step::new(dialect, &after.name, Target::Index(b), &sql, ""));
        }
    }
    Ok(steps)
}
