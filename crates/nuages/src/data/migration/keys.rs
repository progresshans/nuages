//! Index edits have no user-provided SQL. The same diff, with the snapshots
//! swapped, supplies the inverse. Only a whole batch of key edits is reversible.
use super::{Change, Migration, Table, schema::ident};
use crate::{Error, Result, data::Kind, db::Dialect};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    pub unique: bool,
    pub columns: Vec<String>,
}

impl Table {
    fn keys_missing_from(&self, other: &Self) -> Vec<Key> {
        let mut keys = Vec::new();
        for (unique, keys_here, keys_there) in [
            (false, &self.indexes, &other.indexes),
            (true, &self.unique, &other.unique),
        ] {
            for columns in keys_here {
                if !keys_there.contains(columns) {
                    keys.push(Key {
                        unique,
                        columns: columns.clone(),
                    });
                }
            }
        }
        keys
    }

    pub(super) fn key_change(&self, model: &str, before: &Self) -> Result<Change> {
        let add = self.keys_missing_from(before);
        let remove = before.keys_missing_from(self);
        if add.is_empty() && remove.is_empty() {
            return Err(Error::Schema(format!("expected a key change on {model}")));
        }
        Ok(Change::AlterKeys {
            model: model.to_owned(),
            add,
            remove,
        })
    }
}

pub(super) struct DuplicateCheck {
    pub sql: String,
    pub label: String,
    primary: Kind,
}

impl DuplicateCheck {
    fn new(table: &Table, key: &Key, dialect: Dialect) -> Result<Self> {
        // Unique keys with a NULL member do not collide on the three engines.
        // Never report the actual key contents (they may be private).
        let mut present = Vec::new();
        let mut group = Vec::new();
        for c in &key.columns {
            let field = table.column(c)?;
            let name = ident(c);
            present.push(format!("{name} IS NOT NULL"));
            // MySQL can truncate comparisons when grouping LONGTEXT. Group
            // on the full bounded target before converting it to VARCHAR.
            if dialect == Dialect::MySql && field.kind == Kind::Text {
                let n = field.max_len.filter(|n| *n <= 768).ok_or_else(|| {
                    Error::Schema(format!(
                        "MySQL needs a bounded max_len for {}.{c}",
                        table.name
                    ))
                })?;
                group.push(format!(
                    "CAST({name} AS CHAR({n}) CHARACTER SET utf8mb4) COLLATE utf8mb4_0900_bin"
                ));
            } else {
                group.push(name);
            }
        }
        Ok(Self {
            sql: format!(
                "SELECT MIN(id), MAX(id) FROM {} WHERE {} GROUP BY {} HAVING COUNT(*) > 1 ORDER BY MIN(id) LIMIT 1",
                ident(&table.name),
                present.join(" AND "),
                group.join(", ")
            ),
            label: format!("{}({})", table.name, key.columns.join(", ")),
            primary: table.column("id")?.kind,
        })
    }

    pub fn verify(&self, conflict: Option<crate::db::Row>) -> Result<()> {
        let Some(row) = conflict else { return Ok(()) };
        let first = super::diagnostic_id(&row, 0, self.primary)?;
        let last = super::diagnostic_id(&row, 1, self.primary)?;
        Err(Error::Schema(format!(
            "duplicate rows for UNIQUE {} (ids {first} and {last}). Resolve the conflicting rows and retry the migration",
            self.label
        )))
    }
}

impl Migration {
    pub(super) fn checks(&self, dialect: Dialect, reverse: bool) -> Result<Vec<DuplicateCheck>> {
        let mut checks = Vec::new();
        for operation in &self.operations {
            if let Change::AlterKeys { model, add, remove } = operation {
                let added = if reverse { remove } else { add };
                for key in added.iter().filter(|k| k.unique) {
                    checks.push(DuplicateCheck::new(
                        &self.after.models[model],
                        key,
                        dialect,
                    )?);
                }
            }
        }
        Ok(checks)
    }

    #[cfg(feature = "sqlite")]
    pub(super) fn inverse(&self) -> Result<Self> {
        if !self.reversible {
            return Err(Error::Schema(format!(
                "migration {} is irreversible. Restore a verified backup before rolling back this change",
                self.id
            )));
        }
        let mut inverse = Self {
            version: self.version,
            id: self.id,
            parent: None,
            before: self.after.clone(),
            after: self.before.clone(),
            operations: self.before.changes_from(&self.after)?,
            statements: Vec::new(),
            script: Vec::new(),
            reversible: true,
        };
        inverse.script = super::sqlite::compile(&inverse)?;
        Ok(inverse)
    }
}
