//! Only persisted attributes belong in migration history. A form label, input
//! rule, or resource policy cannot turn into a database change.
use super::super::{Field, Kind, OnDelete, Revision};
use super::HISTORY;
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Operations refer to objects in the immutable after-state, in dependency
/// order within each group. No engine-specific SQL appears in these steps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Change {
    AddModule { name: String },
    CreateTable { model: String },
    AddColumn { model: String, column: String },
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Schema {
    pub modules: BTreeMap<String, String>,
    pub models: BTreeMap<String, Table>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Table {
    pub name: String,
    pub columns: Vec<Column>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Column {
    pub name: String,
    pub kind: Kind,
    pub nullable: bool,
    pub unique: bool,
    pub default: Option<bool>,
    pub max_len: Option<usize>,
    pub target: Option<String>,
    pub on_delete: Option<OnDelete>,
}

impl Column {
    fn sqlite_sql(&self) -> Result<String> {
        let name = ident(&self.name);
        let mut sql = match self.kind {
            Kind::Key => format!("{name} INTEGER PRIMARY KEY AUTOINCREMENT CHECK ({name} > 0)"),
            Kind::Revision => format!(
                "{name} INTEGER DEFAULT 1 CHECK ({name} BETWEEN 1 AND {})",
                Revision::MAX
            ),
            Kind::Text => {
                let length = self
                    .max_len
                    .map(|n| format!(" AND length({name}) <= {n}"))
                    .unwrap_or_default();
                format!("{name} TEXT COLLATE BINARY CHECK (instr({name}, char(0)) = 0{length})")
            }
            Kind::Bool => format!("{name} INTEGER CHECK ({name} IN (0, 1))"),
            Kind::Ref => {
                let Some(target) = &self.target else {
                    return Err(Error::Schema(format!("missing target for {name}")));
                };
                let action = match self.on_delete {
                    Some(OnDelete::Restrict) => "RESTRICT",
                    Some(OnDelete::Cascade) => "CASCADE",
                    Some(OnDelete::SetNull) if self.nullable => "SET NULL",
                    _ => return Err(Error::Schema(format!("invalid deletion rule for {name}"))),
                };
                format!(
                    "{name} INTEGER REFERENCES {} (id) ON DELETE {action}",
                    ident(target)
                )
            }
        };
        if !self.nullable && self.kind != Kind::Key {
            sql.push_str(" NOT NULL");
        }
        if self.unique {
            sql.push_str(" UNIQUE");
        }
        if let Some(default) = self.default {
            sql.push_str(if default { " DEFAULT 1" } else { " DEFAULT 0" });
        }
        Ok(sql)
    }
}

impl Table {
    pub fn column(&self, name: &str) -> Result<&Column> {
        self.columns
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| Error::Schema(format!("missing column {}.{name}", self.name)))
    }

    pub(super) fn from_model(name: &str, fields: &[Field]) -> Result<Self> {
        let mut names = BTreeSet::new();
        let mut columns = Vec::new();
        if fields
            .iter()
            .filter(|f| f.kind == Kind::Key && f.column == "id")
            .count()
            != 1
            || fields.iter().filter(|f| f.kind == Kind::Revision).count() > 1
        {
            return Err(Error::Schema(format!(
                "{name} requires one id and at most one revision"
            )));
        }
        for field in fields {
            if !names.insert(field.column.to_ascii_lowercase()) {
                return Err(Error::Schema(format!(
                    "duplicate column {name}.{}",
                    field.column
                )));
            }
            if field
                .related
                .iter()
                .any(|child| !field.target_columns.contains(child))
            {
                return Err(Error::Schema(format!(
                    "unknown related field on {name}.{}",
                    field.name
                )));
            }
            columns.push(Column {
                name: field.column.into(),
                kind: field.kind,
                nullable: field.nullable,
                unique: field.unique,
                default: field.default,
                max_len: field.max_len,
                target: field.target.map(Into::into),
                on_delete: field.on_delete,
            });
        }
        Ok(Self {
            name: name.into(),
            columns,
        })
    }

    fn sqlite_sql(&self) -> Result<String> {
        let columns = self
            .columns
            .iter()
            .map(Column::sqlite_sql)
            .collect::<Result<Vec<_>>>()?;
        Ok(format!(
            "CREATE TABLE {} ({}) STRICT",
            ident(&self.name),
            columns.join(", ")
        ))
    }
}

fn statements(module: &str) -> impl Iterator<Item = &str> {
    module.split(';').map(str::trim).filter(|s| !s.is_empty())
}

pub(super) fn module_object(sql: &str) -> Result<(&str, bool)> {
    let (remaining, table) = if let Some(table) = sql.strip_prefix("CREATE TABLE ") {
        (table, true)
    } else if let Some(index) = sql
        .strip_prefix("CREATE INDEX ")
        .or_else(|| sql.strip_prefix("CREATE UNIQUE INDEX "))
    {
        (index, false)
    } else {
        return Err(Error::Schema(
            "modules require static CREATE TABLE or CREATE INDEX statements".into(),
        ));
    };
    let token = remaining
        .split([' ', '(', '\n', '\t'])
        .next()
        .unwrap_or_default();
    let quoted = token.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
    let name = quoted.unwrap_or(token);
    if name.is_empty()
        || (quoted.is_none() && name.eq_ignore_ascii_case("if"))
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::Schema(
            "module objects require plain, unconditional names".into(),
        ));
    }
    Ok((name, table))
}

impl Schema {
    /// SQLite appends new columns. Ignore declaration-only reorderings while
    /// retaining physical order for exact catalog checks on every replay.
    pub fn align(&mut self, old: &Self) {
        for (name, table) in &mut self.models {
            if let Some(previous) = old.models.get(name) {
                table.columns.sort_by_key(|c| {
                    previous
                        .columns
                        .iter()
                        .position(|p| p.name == c.name)
                        .unwrap_or(usize::MAX)
                });
            }
        }
    }

    pub fn catalog(&self) -> Result<BTreeMap<String, String>> {
        let mut objects = BTreeMap::new();
        let mut tables = BTreeSet::new();
        let mut names = BTreeSet::from([HISTORY.to_owned()]);
        let mut register = |name: &str, sql: String, table: bool| -> Result<()> {
            if !names.insert(name.to_ascii_lowercase()) {
                return Err(Error::Schema(format!(
                    "duplicate or reserved schema name {name}"
                )));
            }
            if table {
                tables.insert(name.to_owned());
            }
            objects.insert(name.to_owned(), sql);
            Ok(())
        };
        for (name, source) in &self.modules {
            if name.is_empty() || statements(source).next().is_none() {
                return Err(Error::Schema("empty module or module name".into()));
            }
            for sql in statements(source) {
                let (name, table) = module_object(sql)?;
                register(name, sql.to_owned(), table)?;
            }
        }
        for (name, table) in &self.models {
            if name.is_empty() {
                return Err(Error::Schema("empty model name".into()));
            }
            register(&table.name, table.sqlite_sql()?, true)?;
        }
        for table in self.models.values() {
            for target in table.columns.iter().filter_map(|c| c.target.as_ref()) {
                if !tables.contains(target) {
                    return Err(Error::Schema(format!(
                        "unregistered reference from {} to {target}",
                        table.name
                    )));
                }
            }
        }
        Ok(objects)
    }

    /// No raw file SQL is trusted: each operation must be reproducible from
    /// the registered tables. Existing data is never dropped or rebuilt.
    pub fn changes_from(&self, old: &Self) -> Result<Vec<Change>> {
        let mut steps = Vec::new();
        for (name, sql) in &old.modules {
            if self.modules.get(name) != Some(sql) {
                return Err(Error::Schema(format!(
                    "changing an existing module ({name}) needs an explicit migration"
                )));
            }
        }
        for name in self.modules.keys() {
            if !old.modules.contains_key(name) {
                steps.push(Change::AddModule { name: name.clone() });
            }
        }
        for (name, before) in &old.models {
            let Some(after) = self.models.get(name) else {
                return Err(Error::Schema(format!(
                    "model removal or rename is ambiguous for {name}"
                )));
            };
            if before.name != after.name || !after.columns.starts_with(&before.columns) {
                return Err(Error::Schema(format!(
                    "renaming, changing or removing columns on {name} needs an explicit migration"
                )));
            }
        }
        for (name, after) in &self.models {
            if let Some(before) = old.models.get(name) {
                for col in &after.columns[before.columns.len()..] {
                    if !col.nullable
                        || col.unique
                        || col.default.is_some()
                        || matches!(col.kind, Kind::Key | Kind::Revision)
                    {
                        return Err(Error::Schema(format!(
                            "only nullable additions without a default or unique constraint are supported ({name}.{})",
                            col.name
                        )));
                    }
                    steps.push(Change::AddColumn {
                        model: name.clone(),
                        column: col.name.clone(),
                    });
                }
            } else {
                steps.push(Change::CreateTable {
                    model: name.clone(),
                });
            }
        }
        Ok(steps)
    }

    /// SQLite v1 spelling is part of the on-disk format, even in a build
    /// that only executes PostgreSQL or MySQL.
    pub fn sqlite_steps(&self, changes: &[Change]) -> Result<Vec<String>> {
        let mut sql = Vec::new();
        for change in changes {
            match change {
                Change::AddModule { name } => {
                    sql.extend(statements(&self.modules[name]).map(str::to_owned))
                }
                Change::CreateTable { model } => sql.push(self.models[model].sqlite_sql()?),
                Change::AddColumn { model, column } => {
                    let table = &self.models[model];
                    let col = table.column(column)?;
                    sql.push(format!(
                        "ALTER TABLE {} ADD COLUMN {}",
                        ident(&table.name),
                        col.sqlite_sql()?
                    ));
                }
            }
        }
        Ok(sql)
    }
}
