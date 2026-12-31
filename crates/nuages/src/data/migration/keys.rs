//! Check existing rows before installing constraints. Reversible changes
//! use the same diff with swapped snapshots.
use super::{Change, CheckExpr, Migration, Table, schema::ident, upgrade::Edit};
mod conditional;
use crate::{Error, Result, data::Kind, db::Dialect};
pub(super) use conditional::ConditionalKey;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Key {
    pub unique: bool,
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<CheckExpr>,
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
impl Key {
    // Use both snapshots: a preexisting model-level unique(field) has a
    // generated name even when its column also carries the legacy flag.
    pub(super) fn inline_column(&self, before: &Table, after: &Table) -> Result<Option<&str>> {
        if self.unique
            && self.predicate.is_none()
            && let [name] = self.columns.as_slice()
            && before.column(name)?.unique != after.column(name)?.unique
        {
            return Ok(Some(name));
        }
        Ok(None)
    }
}

impl Table {
    // Check newly authored files, without rejecting a deployed file that
    // predates this guard. Engines can coalesce redundant declarations.
    fn reject_overlapping_keys(&self) -> Result<()> {
        for names in &self.unique {
            if let [name] = names.as_slice()
                && self.column(name)?.unique
            {
                return Err(Error::Schema(format!(
                    "duplicate UNIQUE on {}.{name}. Declare uniqueness only once on the model or column",
                    self.name
                )));
            }
        }
        Ok(())
    }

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
                        predicate: None,
                    });
                }
            }
        }
        for index in &self.conditional_unique {
            if !other.conditional_unique.contains(index) {
                keys.push(Key {
                    unique: true,
                    columns: index.columns.clone(),
                    predicate: Some(index.predicate.clone()),
                });
            }
        }
        keys
    }

    pub(super) fn key_change(&self, model: &str, before: &Self) -> Result<Option<Change>> {
        let incompatible = || {
            Error::Schema(format!(
                "renaming, changing or removing columns on {model} needs an explicit migration"
            ))
        };
        if before.name != self.name || before.columns.len() > self.columns.len() {
            return Err(incompatible());
        }
        if self.columns.starts_with(&before.columns)
            && self.indexes == before.indexes
            && self.unique == before.unique
            && self.conditional_unique == before.conditional_unique
        {
            return Ok(None);
        }
        let mut add = self.keys_missing_from(before);
        let mut remove = before.keys_missing_from(self);
        for (old, new) in before.columns.iter().zip(&self.columns) {
            if old == new {
                continue;
            }
            if old.name == new.name && old.native != new.native {
                return Err(Error::Schema(format!(
                    "{model}.{}: changing physical storage in place requires a new column and an explicit data migration",
                    old.name
                )));
            }
            let mut changed = old.clone();
            changed.unique = new.unique;
            if &changed != new {
                return Err(incompatible());
            }
            let columns = vec![new.name.clone()];
            if !matches!(
                new.kind,
                Kind::Text
                    | Kind::Integer
                    | Kind::Bool
                    | Kind::Date
                    | Kind::LocalTime
                    | Kind::UtcDateTime
                    | Kind::Decimal { .. }
                    | Kind::WideDecimal { .. }
            ) {
                return Err(Error::Schema(format!(
                    "column uniqueness requires an ordinary scalar field on {model}.{}",
                    new.name
                )));
            }
            if before.unique.contains(&columns) || self.unique.contains(&columns) {
                return Err(Error::Schema(format!(
                    "overlapping UNIQUE declarations on {model}.{}. Change model and column declarations separately",
                    new.name
                )));
            }
            let keys = if new.unique { &mut add } else { &mut remove };
            keys.push(Key {
                unique: true,
                columns,
                predicate: None,
            });
        }
        if add.is_empty() && remove.is_empty() {
            return Err(Error::Schema(format!("expected a key change on {model}")));
        }
        Ok(Some(Change::AlterKeys {
            model: model.to_owned(),
            add,
            remove,
        }))
    }
}

enum Violation {
    Duplicate,
    Check,
    Missing,
}

pub(super) struct ConstraintProbe {
    pub sql: String,
    label: String,
    primary: Kind,
    violation: Violation,
}

impl ConstraintProbe {
    fn unique(table: &Table, key: &Key, dialect: Dialect) -> Result<Self> {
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
        let mut label = format!("{}({})", table.name, key.columns.join(", "));
        if let Some(predicate) = &key.predicate {
            let sql = predicate.sql_for(table, dialect);
            label.push_str(&format!(" WHERE {sql}"));
            present.push(sql);
        }
        let identifier = super::super::native::aggregate_key(dialect, table.scalar_id()?.native);
        Ok(Self {
            sql: format!(
                "SELECT MIN({identifier}), MAX({identifier}) FROM {} WHERE {} GROUP BY {} HAVING COUNT(*) > 1 ORDER BY MIN({identifier}) LIMIT 1",
                ident(&table.name),
                present.join(" AND "),
                group.join(", ")
            ),
            label,
            primary: table.scalar_id()?.kind,
            violation: Violation::Duplicate,
        })
    }

    fn check(table: &Table, expr: &CheckExpr, dialect: Dialect) -> Result<Self> {
        Self::condition(table, &expr.name(table), &expr.sql_for(table, dialect))
    }

    pub(super) fn condition(table: &Table, name: &str, condition: &str) -> Result<Self> {
        // CHECK accepts UNKNOWN. Only a false expression selects a bad row.
        Ok(Self {
            sql: format!(
                "SELECT id FROM {} WHERE NOT {condition} ORDER BY id LIMIT 1",
                ident(&table.name),
            ),
            label: format!("{}.{name} {condition}", table.name),
            primary: table.scalar_id()?.kind,
            violation: Violation::Check,
        })
    }

    fn required(table: &Table, column: &str) -> Result<Self> {
        Ok(Self {
            sql: format!(
                "SELECT id FROM {} WHERE {} IS NULL ORDER BY id LIMIT 1",
                ident(&table.name),
                ident(column)
            ),
            label: format!("{}.{column}", table.name),
            primary: table.scalar_id()?.kind,
            violation: Violation::Missing,
        })
    }

    pub fn preview(&self) -> String {
        let stop = match self.violation {
            Violation::Duplicate => "duplicate ids are found for",
            Violation::Check => "a row violates CHECK",
            Violation::Missing => "a row contains NULL in",
        };
        format!("-- Stop if {stop} {}\n{};\n", self.label, self.sql)
    }

    pub fn verify(&self, conflict: Option<crate::db::Row>) -> Result<()> {
        let Some(row) = conflict else { return Ok(()) };
        let first = super::diagnostic_id(&row, 0, self.primary)?;
        let reason = match self.violation {
            Violation::Missing => format!(
                "{} contains NULL at row id {first}. Fill missing values and retry the migration",
                self.label
            ),
            Violation::Check => format!(
                "CHECK {} failed for row id {first}. Correct the row and retry the migration",
                self.label
            ),
            Violation::Duplicate => {
                let last = super::diagnostic_id(&row, 1, self.primary)?;
                format!(
                    "duplicate rows for UNIQUE {} (ids {first} and {last}). Resolve the conflicting rows and retry the migration",
                    self.label
                )
            }
        };
        Err(Error::Schema(reason))
    }
}

impl super::Schema {
    pub(super) fn check_changed_keys(&self, before: &Self) -> Result<()> {
        for (name, table) in &self.models {
            let old = before.models.get(name);
            if old != Some(table) {
                if let Some(old) = old {
                    old.reject_overlapping_keys()?;
                }
                table.reject_overlapping_keys()?;
            }
        }
        Ok(())
    }
}

impl Migration {
    pub(super) fn check_key_declarations(&self) -> Result<()> {
        self.after.check_changed_keys(&self.before)
    }

    pub(super) fn checks(&self, dialect: Dialect, reverse: bool) -> Result<Vec<ConstraintProbe>> {
        let mut checks = Vec::new();
        for operation in &self.operations {
            if let Change::AlterKeys { model, add, remove } = operation {
                let added = if reverse { remove } else { add };
                for key in added.iter().filter(|k| k.unique) {
                    checks.push(ConstraintProbe::unique(
                        &self.after.models[model],
                        key,
                        dialect,
                    )?);
                }
            } else if let Change::AlterChecks { model, add, remove } = operation {
                for expr in if reverse { remove } else { add } {
                    checks.push(ConstraintProbe::check(
                        &self.after.models[model],
                        expr,
                        dialect,
                    )?);
                }
            } else if let Change::Transform { model, edits } = operation {
                let table = &self.after.models[model];
                for edit in edits {
                    if let Edit::Nullability { field } = edit
                        && !table.column(field)?.nullable
                    {
                        checks.push(ConstraintProbe::required(table, field)?);
                    } else if let Edit::Narrow { field } = edit {
                        let max = table.column(field)?.max_len.ok_or(Error::Internal)?;
                        let length = match dialect {
                            Dialect::Sqlite => "length",
                            Dialect::Postgres | Dialect::MySql => "CHAR_LENGTH",
                        };
                        let condition = format!("({length}({}) <= {max})", ident(field));
                        checks.push(ConstraintProbe::condition(table, field, &condition)?);
                    } else if let Some(check) = self.unit_check(model, edit)? {
                        checks.push(check);
                    }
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
            program: self.program.clone(),
            operations: if self.program.is_some() {
                self.operations.clone()
            } else {
                self.before.changes_from(&self.after)?
            },
            statements: Vec::new(),
            script: Vec::new(),
            reversible: true,
        };
        inverse.script = super::sqlite::compile(&inverse)?;
        Ok(inverse)
    }
}
