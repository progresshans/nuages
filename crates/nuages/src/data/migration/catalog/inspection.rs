//! One source of eligibility decisions for Rust drafts and catalog reports.
//! Keep raw declarations (which can contain literals) out of both outputs.
use super::{Column, Dialect, Table, draft};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DraftStatus {
    /// All columns can be represented in the generated storage model.
    Generated,
    /// A complete key and some data columns are readable. Declare the
    /// desired subset explicitly with [super::Existing::partial].
    Partial,
    /// No usable key and data subset, or no accessible ordinary table.
    Skipped,
}

/// A stable identifier and an operator-facing explanation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct DraftIssue {
    pub code: &'static str,
    pub message: &'static str,
}

const fn issue(code: &'static str, message: &'static str) -> DraftIssue {
    DraftIssue { code, message }
}
pub(super) const MISSING: DraftIssue =
    issue("missing_table", "table not found in the current catalog");

#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct DraftTable {
    /// Unsupported identifiers are withheld from source and diagnostics.
    pub table: Option<String>,
    pub status: DraftStatus,
    /// Name of the generated Rust model, when available.
    pub model: Option<String>,
    pub issue: Option<DraftIssue>,
    pub columns: Vec<DraftColumn>,
}

#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct DraftColumn {
    pub position: usize,
    pub name: Option<String>,
    /// A recognized physical type, without user-supplied DDL.
    pub storage: String,
    pub max_len: Option<usize>,
    pub nullable: bool,
    pub primary_key: Option<usize>,
    /// Physical scalar before optionality, key or relationship wrappers.
    pub scalar: Option<&'static str>,
    /// Blocks inclusion in a complete draft.
    pub issue: Option<DraftIssue>,
    /// May be readable, but the business encoding needs review.
    pub caution: Option<DraftIssue>,
}

impl DraftTable {
    pub(super) fn skipped(name: Option<&str>, why: DraftIssue) -> Self {
        Self {
            table: name.map(str::to_owned),
            status: DraftStatus::Skipped,
            model: None,
            issue: Some(why),
            columns: vec![],
        }
    }

    pub(super) fn inspect(dialect: Dialect, name: &str, table: &Table) -> Self {
        if !draft::identifier(name) {
            return Self::skipped(
                None,
                issue("table_name", "unsupported ASCII table identifier"),
            );
        }
        if !table.base_table {
            return Self::skipped(
                Some(name),
                issue("table_kind", "expected an ordinary table"),
            );
        }
        let mut fields = BTreeSet::new();
        let columns = table
            .columns
            .iter()
            .enumerate()
            .map(|(index, col)| {
                let unique = fields.insert(col.name.to_ascii_uppercase());
                DraftColumn::inspect(dialect, col, index + 1, unique)
            })
            .collect::<Vec<_>>();
        let mut keys = columns
            .iter()
            .filter(|c| c.primary_key.is_some())
            .collect::<Vec<_>>();
        keys.sort_unstable_by_key(|c| c.primary_key);
        let valid_key = match keys.as_slice() {
            [] => false,
            [c] => {
                c.name.as_deref() == Some("id")
                    && c.primary_key == Some(1)
                    && !c.nullable
                    && c.scalar == Some("i64")
            }
            keys => keys.iter().enumerate().all(|(i, c)| {
                c.primary_key == Some(i + 1)
                    && !c.nullable
                    && c.issue.is_none()
                    && matches!(c.scalar, Some("i64" | "String" | "bool"))
                    && !table.columns[c.position - 1].identity
            }),
        };
        let (status, why) = if !valid_key {
            (
                DraftStatus::Skipped,
                Some(issue(
                    "primary_key",
                    "expected a non-null integer id or ordered, non-null integer, text or boolean key members",
                )),
            )
        } else if columns.iter().all(|c| c.issue.is_none()) {
            (DraftStatus::Generated, None)
        } else if columns
            .iter()
            .any(|c| c.primary_key.is_none() && c.issue.is_none())
        {
            (
                DraftStatus::Partial,
                Some(issue(
                    "partial_columns",
                    "review the supported columns for a partial read",
                )),
            )
        } else {
            (
                DraftStatus::Skipped,
                Some(issue(
                    "no_data_columns",
                    "no supported data columns besides the key",
                )),
            )
        };
        Self {
            table: Some(name.to_owned()),
            status,
            model: None,
            issue: why,
            columns,
        }
    }
}

impl DraftColumn {
    fn inspect(dialect: Dialect, col: &Column, position: usize, unique: bool) -> Self {
        let storage = storage(col);
        let scalar = col.scalar(dialect);
        let why = if !unique || !draft::field_name(&col.name) {
            Some(issue("column_name", "no unambiguous Rust field name"))
        } else if col.generated || (col.identity && col.name != "id") {
            Some(issue("generated_column", "generated by the database"))
        } else if col.declared.trim().is_empty() {
            Some(issue("undeclared_type", "no declared type"))
        } else if scalar.is_none() {
            Some(match col.data_type.as_str() {
                "boolean" if dialect == Dialect::Postgres => issue(
                    "native_boolean",
                    "PostgreSQL boolean requires native predicates and bindings",
                ),
                "bigint unsigned" => issue("unsigned_range", "BIGINT UNSIGNED can exceed i64"),
                "date" | "time" | "datetime" | "timestamp" | "timestamptz" => issue(
                    "temporal_encoding",
                    "review temporal representation and time zone",
                ),
                "json" | "jsonb" => issue(
                    "json_encoding",
                    "review native JSON storage and null handling",
                ),
                "uuid" => issue("uuid_encoding", "native UUID requires explicit conversion"),
                _ if storage.starts_with("decimal") || storage.starts_with("numeric") => issue(
                    "decimal_encoding",
                    "review precision and scale before converting to integer units",
                ),
                _ => issue("unsupported_type", "unsupported physical type"),
            })
        } else {
            None
        };
        Self {
            position,
            name: draft::identifier(&col.name).then(|| col.name.clone()),
            storage,
            max_len: col.max_len,
            nullable: col.nullable,
            primary_key: col.primary_key,
            scalar: scalar.filter(|_| why.is_none()),
            issue: why,
            caution: caution(col, dialect),
        }
    }
}

pub(super) fn caution(col: &Column, dialect: Dialect) -> Option<DraftIssue> {
    match (dialect, col.data_type.as_str()) {
        (Dialect::Postgres, kind) if crate::data::PgType::from_type(kind).is_some() => Some(issue(
            "native_collection",
            "check one-dimensional, one-based arrays without null elements and representable range endpoints",
        )),
        (Dialect::Sqlite, "bool" | "boolean") => Some(issue(
            "boolean_values",
            "verify that stored flags contain only 0 or 1",
        )),
        (Dialect::MySql, "tinyint" | "tinyint unsigned")
            if col.declared.starts_with("tinyint(1)") =>
        {
            Some(issue(
                "integer_or_flag",
                "kept TINYINT(1) as an integer. Check whether it represents a flag",
            ))
        }
        (Dialect::MySql, kind) if kind.ends_with(" unsigned") && col.scalar(dialect).is_some() => {
            Some(issue(
                "unsigned_integer",
                "unsigned integer widened to i64 for reading",
            ))
        }
        _ => None,
    }
}

pub(super) fn storage(col: &Column) -> String {
    let kind = col.data_type.as_str();
    let base = kind.split_once('(').map_or(kind, |(name, _)| name.trim());
    match base {
        "numeric" | "decimal" => {
            // Retain precision and scale only for canonical numeric arguments.
            let declared = col.declared.trim().to_ascii_lowercase();
            if let Some((p, s)) = declared
                .strip_prefix(base)
                .map(str::trim)
                .and_then(|s| s.strip_prefix('('))
                .and_then(|s| s.strip_suffix(')'))
                .and_then(|s| s.split_once(','))
                && let (Ok(p), Ok(s)) = (p.trim().parse::<u32>(), s.trim().parse::<i32>())
            {
                return format!("{base}({p},{s})");
            }
            base.to_owned()
        }
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint"
        | "tinyint unsigned" | "smallint unsigned" | "mediumint unsigned" | "int unsigned"
        | "bigint unsigned" | "bool" | "boolean" | "varchar" | "char" | "text" | "tinytext"
        | "mediumtext" | "longtext" | "uuid" | "date" | "datetime" | "time" | "timestamp"
        | "timestamptz" | "json" | "jsonb" | "blob" | "longblob" | "bytea" | "real" | "double"
        | "float" => base.to_owned(),
        kind if crate::data::PgType::from_type(kind).is_some() => base.to_owned(),
        _ => "unknown".to_owned(),
    }
}
