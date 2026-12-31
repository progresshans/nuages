//! Only persisted attributes belong in migration history. A form label, input
//! rule, or resource policy cannot turn into a database change.
use super::super::{Kind, LiteralDefault, Model, OnDelete, Revision};
use super::{CheckExpr, HISTORY, Module, modules};
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Operations refer to objects in immutable before/after snapshots, in dependency
/// order within each group. No engine-specific SQL appears in these steps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Change {
    Data {
        name: String,
        version: u32,
        models: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversion: Option<super::historical::Conversion>,
        source_hash: Option<String>,
        reversible: bool,
    },
    AddModule {
        name: String,
    },
    UpgradeModule {
        name: String,
        from: u32,
        to: u32,
    },
    DropTable {
        model: String,
    },
    DropColumn {
        model: String,
        column: String,
    },
    CreateTable {
        model: String,
    },
    AddColumn {
        model: String,
        column: String,
    },
    ColumnMetadata {
        model: String,
        column: String,
    },
    AlterKeys {
        model: String,
        add: Vec<super::keys::Key>,
        remove: Vec<super::keys::Key>,
    },
    AlterChecks {
        model: String,
        add: Vec<CheckExpr>,
        remove: Vec<CheckExpr>,
    },
    RenameModel {
        from: String,
        to: String,
    },
    Transform {
        model: String,
        edits: Vec<super::upgrade::Edit>,
    },
}

impl Change {
    pub(super) fn reversible_version(&self) -> Option<u32> {
        match self {
            Self::Data {
                reversible: true, ..
            } => Some(7),
            Self::AlterKeys { .. } => Some(4),
            Self::AlterChecks { .. } => Some(5),
            _ => None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Schema {
    pub modules: BTreeMap<String, Module>,
    pub models: BTreeMap<String, Table>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    // An empty tuple preserves the implicit id and exact historical digest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub primary: Vec<String>,
    // All names below are physical. Optional metadata keeps P0/P1 snapshots
    // and their exact generated SQL unchanged when these features are absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unique: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indexes: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditional_unique: Vec<super::keys::ConditionalKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckExpr>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Column {
    pub name: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native: bool,
    pub nullable: bool,
    pub unique: bool,
    pub default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literal_default: Option<LiteralDefault<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated: Option<crate::data::GeneratedExpression<String>>,
    pub max_len: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_tablespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    pub target: Option<String>,
    pub on_delete: Option<OnDelete>,
}

impl Column {
    pub(super) fn read_sql(&self, dialect: crate::db::Dialect) -> String {
        let col = ident(&self.name);
        if self.native {
            super::super::native::read(dialect, self.kind, &col)
        } else {
            col
        }
    }

    fn sqlite_sql(&self, composite: bool) -> Result<String> {
        let name = ident(&self.name);
        let mut sql = match self.kind {
            Kind::Key => format!("{name} INTEGER PRIMARY KEY AUTOINCREMENT CHECK ({name} > 0)"),
            Kind::UuidKey => format!("{} PRIMARY KEY", sqlite_uuid(&name)),
            Kind::Revision => format!(
                "{name} INTEGER DEFAULT 1 CHECK ({name} BETWEEN 1 AND {})",
                Revision::MAX
            ),
            Kind::WideDecimal { precision, scale } => {
                let base = super::super::wide::offset(precision, scale)? as u128;
                let width = usize::from(precision) + 1;
                let zero = "0".repeat(width);
                let end = base * 2;
                format!(
                    "{name} TEXT COLLATE BINARY CHECK (length({name}) = {width} AND instr({name},char(0)) = 0 AND {name} NOT GLOB '*[^0-9]*' AND {name} > '{zero}' AND {name} < '{end}')"
                )
            }
            Kind::Pg(_) => {
                return Err(Error::Schema(
                    crate::data::postgres::REQUIRES_POSTGRES.into(),
                ));
            }
            Kind::Binary => format!("{name} BLOB CHECK (typeof({name}) IN ('blob', 'null'))"),
            Kind::Float => format!(
                "{name} REAL CHECK ({name} BETWEEN -1.7976931348623157e308 AND 1.7976931348623157e308)"
            ),
            Kind::Document => format!("{name} TEXT COLLATE BINARY"),
            Kind::Text => {
                let length = self
                    .max_len
                    .map(|n| format!(" AND length({name}) <= {n}"))
                    .unwrap_or_default();
                format!("{name} TEXT COLLATE BINARY CHECK (instr({name}, char(0)) = 0{length})")
            }
            Kind::Bool => format!("{name} INTEGER CHECK ({name} IN (0, 1))"),
            Kind::Integer => match self.min {
                Some(min) => format!("{name} INTEGER CHECK ({name} >= {min})"),
                None => format!("{name} INTEGER"),
            },
            Kind::Date | Kind::LocalTime | Kind::UtcDateTime | Kind::Decimal { .. } => {
                let (min, max) = self.kind.encoded_range()?;
                format!("{name} INTEGER CHECK ({name} BETWEEN {min} AND {max})")
            }
            Kind::Ref | Kind::UuidRef => {
                let storage = if self.kind == Kind::UuidRef {
                    sqlite_uuid(&name)
                } else {
                    format!("{name} INTEGER")
                };
                let Some(target) = &self.target else {
                    return Err(Error::Schema(format!("missing target for {name}")));
                };
                let action = match self.on_delete {
                    Some(OnDelete::Restrict) => "RESTRICT",
                    Some(OnDelete::Cascade) => "CASCADE",
                    Some(OnDelete::SetNull) if self.nullable => "SET NULL",
                    _ => return Err(Error::Schema(format!("invalid deletion rule for {name}"))),
                };
                if composite {
                    storage
                } else {
                    format!(
                        "{storage} REFERENCES {} (id) ON DELETE {action}",
                        ident(target)
                    )
                }
            }
        };
        if let Some(expression) = &self.generated {
            // SQLite promotes overflowing integer arithmetic to floating
            // point. Inspect the expression before INTEGER affinity can
            // round it back into the stored range, including MIN - 1.
            let value = expression.sql();
            sql.push_str(&format!(
                " GENERATED ALWAYS AS {value} STORED CHECK (typeof({value}) IN ('integer','null'))"
            ));
        }
        if !self.nullable && self.kind != Kind::Key {
            sql.push_str(" NOT NULL");
        }
        if self.unique {
            sql.push_str(" UNIQUE");
        }
        if let Some(default) = self.default_sql(crate::db::Dialect::Sqlite) {
            sql.push_str(" DEFAULT ");
            sql.push_str(&default);
        }
        Ok(sql)
    }
}

fn sqlite_uuid(name: &str) -> String {
    // GLOB matches the whole string case-sensitively. Explicitly exclude
    // embedded NULs, which terminate SQLite text pattern matching early.
    let pattern = [8, 4, 4, 4, 12].map(|n| "[0-9a-f]".repeat(n)).join("-");
    format!(
        "{name} TEXT COLLATE BINARY CHECK (instr({name}, char(0)) = 0 AND {name} GLOB '{pattern}')"
    )
}

struct Definition {
    table: &'static str,
    fields: &'static [crate::data::Field],
    primary: &'static [&'static str],
    scope: Option<&'static str>,
    unique: &'static [&'static [&'static str]],
    indexes: &'static [&'static [&'static str]],
    conditional: Vec<(&'static [&'static str], CheckExpr)>,
    checks: Vec<CheckExpr>,
    text_rule: fn(&str) -> Option<crate::data::TextRule>,
    validator: fn(&str) -> Option<crate::data::FieldValidator>,
}

impl Table {
    /// Only a generated integer identity owns a sequence or AUTO_INCREMENT.
    /// A tuple member named id never supplies a counter.
    pub(super) fn generated_integer_id(&self) -> bool {
        self.primary.is_empty() && self.columns.iter().any(|c| c.kind == Kind::Key)
    }

    pub(super) fn primary_member(&self, name: &str) -> bool {
        self.primary.iter().any(|column| column == name)
    }

    // A payload/key component named id is still not a scalar object ID.
    // Diagnose operations with an ObjectId cursor before constructing SQL.
    pub(super) fn scalar_id(&self) -> Result<&Column> {
        if !self.primary.is_empty() {
            return Err(Error::Schema(format!(
                "{} has a composite primary key; this operation requires a single object ID",
                self.name
            )));
        }
        self.column("id")
    }

    pub fn column(&self, name: &str) -> Result<&Column> {
        self.columns
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| Error::Schema(format!("missing column {}.{name}", self.name)))
    }

    pub(super) fn from_model<M: Model>() -> Result<Self> {
        Self::from_fields(Definition {
            table: M::TABLE,
            fields: M::FIELDS,
            primary: &[],
            scope: M::SCOPE,
            unique: M::UNIQUE,
            indexes: M::INDEXES,
            conditional: M::conditional_unique(),
            checks: M::checks(),
            text_rule: M::text_rule,
            validator: M::validator,
        })
    }

    pub(super) fn from_composite<M: crate::data::CompositeModel>() -> Result<Self> {
        if M::FIELDS
            .iter()
            .any(|f| M::PRIMARY.contains(&f.name) && f.generated_on_omission())
        {
            return Err(Error::Schema(format!(
                "{} requires explicit values for every primary key member",
                M::NAME
            )));
        }
        if M::PRIMARY.len() < 2 {
            return Err(Error::Schema(format!(
                "{} needs at least two primary key fields",
                M::NAME
            )));
        }
        Self::from_fields(Definition {
            table: M::TABLE,
            fields: M::FIELDS,
            primary: M::PRIMARY,
            scope: None,
            unique: M::UNIQUE,
            indexes: M::INDEXES,
            conditional: Vec::new(),
            checks: M::checks(),
            text_rule: M::text_rule,
            validator: M::validator,
        })
    }

    fn from_fields(model: Definition) -> Result<Self> {
        let name = model.table;
        let fields = model.fields;
        let physical = |field: &str| -> Result<String> {
            fields
                .iter()
                .find(|f| f.name == field)
                .map(|f| f.column.to_owned())
                .ok_or_else(|| Error::Schema(format!("unknown field {name}.{field}")))
        };
        let groups = |groups: &[&[&str]]| -> Result<Vec<Vec<String>>> {
            let mut keys = Vec::new();
            for group in groups {
                keys.push(
                    group
                        .iter()
                        .map(|n| physical(n))
                        .collect::<Result<Vec<_>>>()?,
                );
            }
            // Declaration order between constraints is immaterial. The order
            // of columns within each key is part of its storage semantics.
            keys.sort();
            Ok(keys)
        };
        let primary = model
            .primary
            .iter()
            .map(|f| physical(f))
            .collect::<Result<Vec<_>>>()?;
        let scope = model.scope.map(physical).transpose()?;
        let mut unique = groups(model.unique)?;
        if let Some(scope) = &scope {
            let parent = vec![scope.clone(), "id".into()];
            if let Err(i) = unique.binary_search(&parent) {
                unique.insert(i, parent);
            }
        }
        let indexes = groups(model.indexes)?;
        let mut conditional_unique = Vec::new();
        for (keys, predicate) in model.conditional {
            let columns = keys
                .iter()
                .map(|field| physical(field))
                .collect::<Result<_>>()?;
            conditional_unique.push(super::keys::ConditionalKey { columns, predicate });
        }
        conditional_unique.sort();
        let mut checks = model.checks;
        // Materialize upper bounds as ordinary named checks. Old snapshots
        // and databases without an upper bound keep their original digest.
        for field in fields {
            if field.generated.is_some()
                && (field.factory
                    || field.create
                    || field.update
                    || field.timestamp.is_some()
                    || (model.validator)(field.name).is_some())
            {
                return Err(Error::Schema(format!(
                    "generated field {name}.{} cannot accept input",
                    field.name
                )));
            }
            if let Some(max) = field.max {
                if field.kind != Kind::Integer
                    || field.min.is_some_and(|min| min > max)
                    || matches!(field.literal_default, Some(LiteralDefault::Integer(n)) if n > max)
                {
                    return Err(Error::Schema(format!(
                        "invalid upper bound on {name}.{}",
                        field.column
                    )));
                }
                let check = CheckExpr::Compare {
                    column: field.column.into(),
                    relation: super::CheckOp::Lte,
                    right: super::CheckValue::Integer(max),
                };
                if !checks.contains(&check) {
                    checks.push(check);
                }
            }
        }
        checks.sort();
        let mut names = BTreeSet::new();
        let mut columns = Vec::new();
        if primary.is_empty()
            && fields
                .iter()
                .filter(|f| f.kind.is_key() && f.column == "id")
                .count()
                != 1
            || fields.iter().filter(|f| f.kind == Kind::Revision).count() > 1
        {
            return Err(Error::Schema(format!(
                "{name} requires one id and at most one revision"
            )));
        }
        for field in fields {
            if let Some(value) = field.default_value() {
                field
                    .check_input(&value, (model.validator)(field.name))
                    .map_err(|err| {
                        Error::Schema(format!("{name}.{} default fails {}", field.name, err.code))
                    })?;
            }
            if let Some(crate::data::TextFormat::Choices(choices)) = field.text_format
                && (field.multiline
                    || choices
                        .iter()
                        .any(|(value, _)| field.validate_text(value).is_err()))
            {
                return Err(Error::Schema(format!(
                    "{name}.{} needs single-line choices that fit the column",
                    field.name
                )));
            }
            if let Some(LiteralDefault::Text(value)) = field.literal_default
                && let Some(rule) = (model.text_rule)(field.name)
                && !rule.accepts_stored(value)
            {
                return Err(Error::Schema(format!(
                    "{name}.{} requires a canonical text default",
                    field.name
                )));
            }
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
                native: field.native,
                nullable: field.nullable,
                unique: field.unique,
                default: field.default,
                generated: field
                    .generated
                    .map(|expr| expr.physical(physical))
                    .transpose()?,
                literal_default: field.literal_default.map(|v| match v {
                    LiteralDefault::Now => LiteralDefault::Now,
                    LiteralDefault::Integer(n) => LiteralDefault::Integer(n),
                    LiteralDefault::Text(s) => LiteralDefault::Text(s.to_owned()),
                }),
                max_len: field.max_len,
                db_comment: field.db_comment.map(str::to_owned),
                db_tablespace: field.db_tablespace.map(str::to_owned),
                min: field.min,
                target: field.target.map(Into::into),
                on_delete: field.on_delete,
            });
        }
        Ok(Self {
            name: name.into(),
            columns,
            primary,
            scope,
            unique,
            indexes,
            conditional_unique,
            checks,
        })
    }

    fn validate_keys(&self) -> Result<()> {
        self.validate_conditional()?;
        if self.primary.is_empty() {
            let id = self.column("id")?;
            if !id.kind.is_key()
                || id.nullable
                || self.columns.iter().filter(|c| c.kind.is_key()).count() != 1
            {
                return Err(Error::Schema(format!(
                    "{} requires one non-null primary key named id",
                    self.name
                )));
            }
        } else {
            if self.primary.len() < 2
                || self.scope.is_some()
                || self
                    .columns
                    .iter()
                    .any(|c| c.kind.is_key() || c.kind == Kind::Revision)
            {
                return Err(Error::Schema(format!(
                    "invalid composite primary key on {}",
                    self.name
                )));
            }
            for name in &self.primary {
                let column = self.column(name)?;
                if column.nullable
                    || column.generated.is_some()
                    || column.default.is_some()
                    || column.literal_default.is_some()
                    || !matches!(
                        column.kind,
                        Kind::Integer
                            | Kind::Text
                            | Kind::Bool
                            | Kind::Date
                            | Kind::LocalTime
                            | Kind::UtcDateTime
                            | Kind::Decimal { .. }
                            | Kind::Ref
                            | Kind::UuidRef
                    )
                {
                    return Err(Error::Schema(format!(
                        "invalid primary key member {}.{name}",
                        self.name
                    )));
                }
            }
        }
        let mut seen = BTreeSet::new();
        for key in self.keys() {
            if key.is_empty() || !seen.insert(key) {
                return Err(Error::Schema(format!(
                    "duplicate or empty key on {}",
                    self.name
                )));
            }
            let mut columns = BTreeSet::new();
            for name in key {
                if matches!(self.column(name)?.kind, Kind::Document | Kind::Binary) {
                    return Err(Error::Schema(format!(
                        "{}.{}: document and blob indexes and unique keys are not supported",
                        self.name, name
                    )));
                }
                if !columns.insert(name) {
                    return Err(Error::Schema(format!(
                        "repeated key column {}.{name}",
                        self.name
                    )));
                }
            }
        }
        if let Some(scope) = &self.scope {
            let field = self.column(scope)?;
            if !field.kind.is_ref()
                || field.nullable
                || field.on_delete != Some(OnDelete::Restrict)
                || !self.unique.contains(&vec![scope.clone(), "id".into()])
            {
                return Err(Error::Schema(format!(
                    "{}.{scope} must be a required restricted scope reference",
                    self.name
                )));
            }
        }
        for column in &self.columns {
            self.validate_metadata(column)?;
            column.validate_default(&self.name)?;
            column.validate_generated(self)?;
            if column.native && !column.kind.supports_native() {
                return Err(Error::Schema(format!(
                    "unsupported native type on {}.{}",
                    self.name, column.name
                )));
            }
            if column.kind.is_ref() != column.target.is_some()
                || column.kind.is_ref() != column.on_delete.is_some()
            {
                return Err(Error::Schema(format!(
                    "invalid reference metadata on {}.{}",
                    self.name, column.name
                )));
            }
            if matches!(column.kind, Kind::UuidKey | Kind::UuidRef)
                && (column.default.is_some() || column.max_len.is_some())
            {
                return Err(Error::Schema(format!(
                    "UUID storage is fixed on {}.{}",
                    self.name, column.name
                )));
            }
            if matches!(column.kind, Kind::Pg(_)) && !column.native {
                return Err(Error::Schema(format!(
                    "{}.{} needs native PostgreSQL storage",
                    self.name, column.name
                )));
            }
            if matches!(column.kind, Kind::Document | Kind::Binary) && column.unique {
                return Err(Error::Schema(format!(
                    "{}.{}: document and blob uniqueness is not supported",
                    self.name, column.name
                )));
            }
            if let Kind::WideDecimal { precision, scale } = column.kind {
                super::super::wide::offset(precision, scale).map_err(|_| {
                    Error::Schema(format!(
                        "{}.{} needs 1..=38 digits and scale <= precision",
                        self.name, column.name
                    ))
                })?;
            }
            if let Kind::Decimal { precision, scale } = column.kind
                && column.kind.encoded_range().is_err()
            {
                return Err(Error::Schema(format!(
                    "{}.{}: Decimal<{precision}, {scale}> requires 1..=18 digits and scale <= precision",
                    self.name, column.name
                )));
            }
            if column.min.is_some() && column.kind != Kind::Integer {
                return Err(Error::Schema(format!(
                    "min requires an integer column ({}.{})",
                    self.name, column.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &Vec<String>> {
        (!self.primary.is_empty())
            .then_some(&self.primary)
            .into_iter()
            .chain(&self.unique)
            .chain(&self.indexes)
    }

    pub(super) fn primary_sql(&self) -> Option<String> {
        (!self.primary.is_empty()).then(|| format!("PRIMARY KEY ({})", column_list(&self.primary)))
    }

    pub fn unique_sql(&self) -> impl Iterator<Item = String> + '_ {
        self.unique.iter().map(|key| {
            format!(
                "CONSTRAINT {} UNIQUE ({})",
                ident(&self.key_name("uq", key)),
                column_list(key)
            )
        })
    }

    pub fn index_name(&self, key: &[String]) -> String {
        self.key_name("ix", key)
    }

    pub fn index_sql(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.index_sql_for(crate::db::Dialect::Sqlite)
    }

    pub(super) fn index_sql_for(
        &self,
        dialect: crate::db::Dialect,
    ) -> impl Iterator<Item = (String, String)> + '_ {
        self.indexes
            .iter()
            .map(move |key| {
                let name = self.index_name(key);
                let sql = format!(
                    "CREATE INDEX {} ON {} ({}){}",
                    ident(&name),
                    ident(&self.name),
                    column_list(key),
                    self.index_placement(key, dialect)
                );
                (name, sql)
            })
            .chain(
                self.conditional_unique
                    .iter()
                    .map(move |key| key.create(self, dialect)),
            )
    }

    pub(super) fn key_name(&self, kind: &str, columns: &[String]) -> String {
        let hash = Sha256::digest(format!("{}.{}", self.name, columns.join(",")));
        format!("nuages_{kind}_{}", hex::encode(&hash[..16]))
    }

    fn sqlite_sql(&self, schema: &Schema) -> Result<String> {
        self.sqlite_create_as(schema, &self.name)
    }

    pub(super) fn sqlite_create_as(&self, schema: &Schema, name: &str) -> Result<String> {
        let mut columns = Vec::new();
        let mut relations = Vec::new();
        for c in &self.columns {
            let pair = schema.scope_pair(self, c)?;
            columns.push(c.sqlite_sql(pair.is_some())?);
            if let Some((scope, parent)) = pair {
                let target = c.target.as_deref().ok_or(Error::Internal)?;
                relations.push(format!(
                    "FOREIGN KEY ({}, {}) REFERENCES {} ({}, id) ON DELETE RESTRICT",
                    ident(scope),
                    ident(&c.name),
                    ident(target),
                    ident(parent)
                ));
            }
        }
        columns.extend(self.primary_sql());
        columns.extend(self.unique_sql());
        columns.extend(self.check_sql());
        columns.extend(relations);
        Ok(format!(
            "CREATE TABLE {} ({}) STRICT",
            ident(name),
            columns.join(", ")
        ))
    }
}

pub(super) fn column_list(columns: &[String]) -> String {
    columns
        .iter()
        .map(|name| ident(name))
        .collect::<Vec<_>>()
        .join(", ")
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
    pub(super) fn table(&self, name: &str) -> Option<&Table> {
        self.models.values().find(|t| t.name == name)
    }

    pub(super) fn uuid_identity(&self) -> Result<Option<&str>> {
        self.modules
            .get("uuid_identity")
            .and_then(Module::legacy)
            .and_then(|sql| statements(sql).next())
            .map(module_object)
            .transpose()
            .map(|entry| entry.and_then(|(name, table)| table.then_some(name)))
    }

    /// A scoped FK has two ordered column pairs. The scope field names may
    /// differ on the two models; only the organization table must coincide.
    pub(super) fn scope_pair<'a>(
        &'a self,
        source: &'a Table,
        field: &Column,
    ) -> Result<Option<(&'a str, &'a str)>> {
        let Some(target) = field.target.as_deref() else {
            return Ok(None);
        };
        let target_model = self.table(target);
        let public_account = self.uuid_identity()?;
        let key = match target_model {
            Some(table) if !table.primary.is_empty() => {
                return Err(Error::Schema(format!(
                    "{}.{} cannot reference the composite primary key on {target}",
                    source.name, field.name
                )));
            }
            Some(table) => table.column("id")?.kind,
            None if public_account == Some(target) => Kind::UuidKey,
            None if field.kind == Kind::UuidRef => {
                return Err(Error::Schema(format!(
                    "{}.{} requires a registered UUID-keyed model for {target}",
                    source.name, field.name
                )));
            }
            None => Kind::Key,
        };
        if !matches!(
            (field.kind, key),
            (Kind::Ref, Kind::Key) | (Kind::UuidRef, Kind::UuidKey)
        ) {
            return Err(Error::Schema(format!(
                "incompatible key on {}.{} -> {target}.id",
                source.name, field.name
            )));
        }
        if field.kind == Kind::UuidRef {
            // The account UUID module keeps its published text schema.
            let inherited = match target_model {
                Some(table) => table.column("id")?.native,
                None => false,
            };
            if inherited != field.native {
                return Err(Error::Schema(format!(
                    "use matching UUID storage on {}.{} and {target}.id",
                    source.name, field.name
                )));
            }
        }
        let parent = target_model.and_then(|t| t.scope.as_deref());
        let fail = || {
            Error::Schema(format!(
                "incompatible scope on {}.{} -> {target}",
                source.name, field.name
            ))
        };
        let Some(scope) = source.scope.as_deref() else {
            if parent.is_some() {
                return Err(fail());
            }
            return Ok(None);
        };
        if field.on_delete != Some(OnDelete::Restrict) {
            return Err(fail());
        }
        let root = source.column(scope)?.target.as_deref().ok_or_else(fail)?;
        if self.table(root).is_none_or(|t| t.scope.is_some()) {
            return Err(fail());
        }
        if field.name == scope {
            return Ok(None);
        }
        if let (Some(t), Some(parent)) = (target_model, parent) {
            if t.column(parent)?.target.as_deref() != Some(root) {
                return Err(fail());
            }
            return Ok(Some((scope, parent)));
        }
        let account = self
            .modules
            .get("accounts")
            .and_then(Module::legacy)
            .and_then(|sql| statements(sql).next())
            .map(module_object)
            .transpose()?;
        if account != Some((target, true)) && public_account != Some(target) {
            return Err(fail());
        }
        Ok(None)
    }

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

    pub(super) fn postgres_only(&self) -> bool {
        self.models.values().any(|table| {
            table
                .columns
                .iter()
                .any(|column| matches!(column.kind, Kind::Pg(_)))
        })
    }

    pub(super) fn require_engine(&self, dialect: crate::db::Dialect) -> Result<()> {
        if dialect != crate::db::Dialect::Postgres && self.postgres_only() {
            return Err(Error::Schema(
                crate::data::postgres::REQUIRES_POSTGRES.into(),
            ));
        }
        Ok(())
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
        for (name, module) in &self.modules {
            let statements = module.ddl(name, crate::db::Dialect::Sqlite)?;
            if name.is_empty() || statements.is_empty() {
                return Err(Error::Schema("empty module or module name".into()));
            }
            for sql in statements {
                let (name, table) = module_object(&sql)?;
                register(name, sql.clone(), table)?;
            }
        }
        for (name, table) in &self.models {
            if name.is_empty() {
                return Err(Error::Schema("empty model name".into()));
            }
            table.validate_keys()?;
            table.validate_checks()?;
            // Neutral catalog users validate identifiers and references
            // on all drivers. SQLite rendering is unavailable for native
            // PostgreSQL collections. for_sqlite rejects such histories
            // before comparing physical definitions or executing any DDL.
            let ddl = if table
                .columns
                .iter()
                .any(|field| matches!(field.kind, Kind::Pg(_)))
            {
                for field in &table.columns {
                    self.scope_pair(table, field)?;
                }
                String::new()
            } else {
                table.sqlite_sql(self)?
            };
            register(&table.name, ddl, true)?;
            for (index, sql) in table.index_sql() {
                register(&index, sql, false)?;
            }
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
    /// the registered tables. Never infer a rename or an unsafe conversion.
    pub fn changes_from(&self, old: &Self) -> Result<Vec<Change>> {
        let mut steps = Vec::new();
        for name in old.modules.keys() {
            if !self.modules.contains_key(name) {
                return Err(Error::Schema(format!(
                    "removing an existing module ({name}) needs an explicit migration"
                )));
            }
        }
        for (name, module) in &self.modules {
            match old.modules.get(name) {
                None => steps.push(Change::AddModule { name: name.clone() }),
                Some(previous) if previous != module => {
                    steps.push(module.transition(name, previous)?)
                }
                Some(_) => {}
            }
        }
        for (name, before) in &old.models {
            let Some(after) = self.models.get(name) else {
                return Err(Error::Schema(format!(
                    "model removal or rename is ambiguous for {name}"
                )));
            };
            // A change to a comment or a secondary index location is
            // independent of tuple identity. Adjust only those annotations
            // before comparing key members, just as for ordinary columns.
            let previous = after.metadata_changes(name, before, &mut steps);
            if before.primary != after.primary
                || before
                    .primary
                    .iter()
                    .any(|name| previous.column(name).ok() != after.column(name).ok())
            {
                return Err(Error::Schema(format!(
                    "changing primary key fields or their order on {name} requires a separate table and data migration"
                )));
            }
            if before.primary.is_empty() && before.column("id")?.kind != after.column("id")?.kind {
                return Err(Error::Schema(format!(
                    "changing the primary key type of {name} requires a separate data migration"
                )));
            }
            if before.scope != after.scope {
                return Err(Error::Schema(format!(
                    "changing scope on {name} needs an explicit migration"
                )));
            }
            if let Some(change) = after.key_change(name, &previous)? {
                steps.push(change);
            }
            if before.checks != after.checks {
                steps.push(after.check_change(name, before));
            }
        }
        for (name, after) in &self.models {
            if let Some(before) = old.models.get(name) {
                for col in &after.columns[before.columns.len()..] {
                    steps.push(self.addition(name, after, col)?);
                }
            } else {
                steps.push(Change::CreateTable {
                    model: name.clone(),
                });
            }
        }
        if let Some(version) = steps.iter().find_map(Change::reversible_version)
            && steps
                .iter()
                .any(|step| step.reversible_version() != Some(version))
        {
            if let Some(Change::UpgradeModule { name, from, to }) = steps
                .iter()
                .find(|step| matches!(step, Change::UpgradeModule { .. }))
            {
                return Err(Error::Schema(format!(
                    "record module {name} v{from} to v{to} with the previous model declarations first, then record key or model CHECK changes separately"
                )));
            }
            return Err(Error::Schema(
                "record model CHECK changes, key changes and table, column or module additions in separate migrations".into(),
            ));
        }
        Ok(steps)
    }

    pub(super) fn addition(&self, name: &str, after: &Table, col: &Column) -> Result<Change> {
        if self.scope_pair(after, col)?.is_some() {
            return Err(Error::Schema(format!(
                "adding a composite foreign key on {name}.{} requires an explicit migration",
                col.name
            )));
        }
        if col.generated.is_some() {
            // A generated addition computes existing rows. Server ADD COLUMN
            // statements run in physical column order.
            col.validate_generated(after)?;
            for field in after
                .columns
                .iter()
                .skip_while(|f| f.name != col.name)
                .skip(1)
            {
                if col
                    .generated
                    .as_ref()
                    .is_some_and(|expr| expr.uses(&field.name))
                {
                    return Err(Error::Schema(format!(
                        "add {}.{} before generated column {}",
                        name, field.name, col.name
                    )));
                }
            }
        } else if let Some(error) = super::upgrade::missing_fill(name, after, col) {
            return Err(error);
        }
        if (!col.nullable && col.generated.is_none())
            || col.unique
            || col.default.is_some()
            || col.literal_default.is_some()
            || col.kind.is_key()
            || col.kind == Kind::Revision
        {
            return Err(Error::Schema(format!(
                "automatic additions require a nullable or generated column without a default or unique constraint ({name}.{})",
                col.name
            )));
        }
        Ok(Change::AddColumn {
            model: name.into(),
            column: col.name.clone(),
        })
    }

    /// SQLite v1 spelling is part of the on-disk format, even in a build
    /// that only executes PostgreSQL or MySQL.
    pub fn sqlite_steps(&self, changes: &[Change]) -> Result<Vec<String>> {
        let mut sql = Vec::new();
        for change in changes {
            match change {
                Change::ColumnMetadata { .. } => {
                    return Err(Error::Schema(
                        "column metadata requires migration format 2".into(),
                    ));
                }
                Change::AlterChecks { .. } => {
                    return Err(Error::Schema(
                        "model CHECK changes require migration format 5".into(),
                    ));
                }
                Change::AlterKeys { .. } => {
                    return Err(Error::Schema(
                        "key changes require migration format 4".into(),
                    ));
                }
                Change::DropColumn { .. } | Change::DropTable { .. } => {
                    return Err(Error::Schema(
                        "destructive changes require migration format 8".into(),
                    ));
                }
                Change::Data { .. } => {
                    return Err(Error::Schema(
                        "registered data changes require migration format 7".into(),
                    ));
                }
                Change::RenameModel { .. } => {
                    return Err(Error::Schema(
                        "model renames require migration format 6".into(),
                    ));
                }
                Change::Transform { .. } => {
                    return Err(Error::Schema(
                        "explicit transformations require migration format 3".into(),
                    ));
                }
                Change::AddModule { name } => {
                    sql.extend(self.modules[name].ddl(name, crate::db::Dialect::Sqlite)?)
                }
                Change::UpgradeModule { name, from, to } => {
                    sql.extend(modules::upgrade(name, *from, *to)?)
                }
                Change::CreateTable { model } => {
                    let table = &self.models[model];
                    sql.push(table.sqlite_sql(self)?);
                    sql.extend(table.index_sql().map(|(_, sql)| sql));
                }
                Change::AddColumn { model, column } => {
                    let table = &self.models[model];
                    let col = table.column(column)?;
                    if col.generated.is_some() {
                        return Err(Error::Schema(
                            "stored generated additions require a table rebuild".into(),
                        ));
                    }
                    sql.push(format!(
                        "ALTER TABLE {} ADD COLUMN {}",
                        ident(&table.name),
                        col.sqlite_sql(false)?
                    ));
                }
            }
        }
        Ok(sql)
    }
}
