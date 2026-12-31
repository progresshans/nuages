//! Physical metadata for existing databases. This is separate from the
//! migration journal and from the logical schema declared by the application.
//! No default expressions, comments, table data or SQL supplied by the caller
//! are needed to draft a model.
use std::collections::BTreeMap;

use crate::{
    Error, Project, Result,
    db::{self, Dialect, Pool, TxMode},
};

mod draft;
mod inspection;
pub use inspection::{DraftColumn, DraftIssue, DraftStatus, DraftTable};
mod existing;
pub use existing::{Existing, ExistingComparison, NativeRead};
mod queries;
#[cfg(test)]
pub(in crate::data::migration) mod tests;

/// Source for review. The result neither registers a model nor creates a
/// migration. Review the warnings before keeping a generated declaration.
#[derive(Debug, serde::Serialize)]
#[non_exhaustive]
pub struct ModelDraft {
    pub source: String,
    pub warnings: Vec<String>,
    /// A result for each requested table, including ones omitted from source.
    pub tables: Vec<DraftTable>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Table {
    pub base_table: bool,
    pub columns: Vec<Column>,
    pub indexes: Vec<Index>,
    pub references: Vec<ForeignKey>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Column {
    pub name: String,
    /// Lowercase storage type. MySQL unsigned integers retain " unsigned".
    pub data_type: String,
    pub declared: String,
    pub max_len: Option<usize>,
    pub nullable: bool,
    /// One-based key position, independent of physical column order.
    pub primary_key: Option<usize>,
    pub identity: bool,
    pub generated: bool,
    pub has_default: bool,
}

impl Column {
    pub(crate) fn scalar(&self, dialect: Dialect) -> Option<&'static str> {
        match (dialect, self.data_type.as_str()) {
            (Dialect::Postgres, kind) if crate::data::PgType::from_type(kind).is_some() => {
                crate::data::PgType::from_type(kind).map(crate::data::PgType::rust_type)
            }
            (Dialect::Sqlite, "real") | (Dialect::Postgres | Dialect::MySql, "double") => {
                Some("f64")
            }
            (Dialect::Sqlite, "blob")
            | (Dialect::Postgres, "bytea")
            | (Dialect::MySql, "tinyblob" | "blob" | "mediumblob" | "longblob") => Some("Binary"),
            (Dialect::Sqlite, "bool" | "boolean") => Some("bool"),
            (_, "bigint")
            | (Dialect::Sqlite, "int" | "integer" | "smallint")
            | (Dialect::Postgres, "integer" | "smallint")
            | (
                Dialect::MySql,
                "tinyint" | "smallint" | "mediumint" | "int" | "tinyint unsigned"
                | "smallint unsigned" | "mediumint unsigned" | "int unsigned",
            ) => Some("i64"),
            (_, "varchar" | "text") | (Dialect::MySql, "tinytext" | "mediumtext" | "longtext") => {
                Some("String")
            }
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Index {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    /// Full, unconditional, ordinary ascending column index.
    pub plain: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ForeignKey {
    pub columns: Vec<String>,
    pub target: String,
    pub target_columns: Vec<String>,
    pub on_delete: String,
    pub on_update: String,
    pub external: bool,
}

impl Project {
    /// Draft storage-only Rust models from an existing database. An empty
    /// list selects user tables. Explicit names refer to physical tables in
    /// SQLite main, PostgreSQL public, or the configured MySQL database.
    /// This operation never runs migrations or reads application rows.
    pub async fn inspect_db(&self, tables: &[&str]) -> Result<ModelDraft> {
        let result = self.inspect_db_report(tables).await?;
        for table in &result.tables {
            if table.issue == Some(inspection::MISSING) {
                let name = table.table.as_deref().ok_or(Error::Internal)?;
                return Err(Error::Schema(format!(
                    "table {name} not found in the current catalog"
                )));
            }
        }
        Ok(result)
    }

    /// Inspect a mixed catalog without losing results for other tables if
    /// a requested name is missing. Invalid or reserved request names are
    /// still errors. Only complete drafts enter the generated Rust source.
    pub async fn inspect_db_report(&self, tables: &[&str]) -> Result<ModelDraft> {
        let pool = self.catalog_pool().await?;
        let catalog = read(&pool).await;
        pool.close().await;
        draft::render(pool.dialect(), &catalog?, tables)
    }
}

fn size(value: Option<i64>) -> Result<Option<usize>> {
    value
        .map(|v| usize::try_from(v).map_err(|_| Error::Storage))
        .transpose()
}

pub(crate) async fn read(pool: &Pool) -> Result<BTreeMap<String, Table>> {
    let mut tx = pool.begin_with(TxMode::Snapshot, None).await?;
    let tables = read_on(&mut tx).await?;
    tx.rollback().await?;
    Ok(tables)
}

pub(crate) async fn read_on(conn: &mut db::Conn) -> Result<BTreeMap<String, Table>> {
    let dialect = conn.dialect();
    let queries = queries::for_engine(dialect);
    let mut tables = BTreeMap::new();
    for row in db::query(queries.tables).fetch_all(&mut *conn).await? {
        let name: String = row.try_get(0)?;
        let table = Table {
            base_table: row.try_get(1)?,
            ..Table::default()
        };
        if tables.insert(name, table).is_some() {
            return Err(Error::Schema("ambiguous table in database catalog".into()));
        }
    }
    for row in db::query(queries.columns).fetch_all(&mut *conn).await? {
        let name: String = row.try_get(0)?;
        let Some(table) = tables.get_mut(&name).filter(|t| t.base_table) else {
            continue;
        };
        let declared: String = row.try_get(2)?;
        let mut data_type: String = row.try_get(3)?;
        let mut max_len = size(row.try_get(4)?)?;
        if dialect == Dialect::Sqlite {
            data_type = declared.trim().to_ascii_lowercase();
            if let Some(len) = data_type
                .strip_prefix("varchar(")
                .and_then(|s| s.strip_suffix(')'))
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|&n| n > 0)
            {
                data_type = "varchar".to_owned();
                max_len = Some(len);
            }
        }
        let identity: bool = row.try_get(7)?;
        table.columns.push(Column {
            name: row.try_get(1)?,
            declared,
            data_type,
            max_len,
            nullable: !identity && row.try_get(5)?,
            primary_key: size(row.try_get(6)?)?,
            identity,
            generated: row.try_get(8)?,
            has_default: row.try_get(9)?,
        });
    }
    for row in db::query(queries.indexes).fetch_all(&mut *conn).await? {
        let name: String = row.try_get(0)?;
        let Some(table) = tables.get_mut(&name).filter(|t| t.base_table) else {
            continue;
        };
        let index_name: String = row.try_get(1)?;
        if table.indexes.last().is_none_or(|i| i.name != index_name) {
            table.indexes.push(Index {
                name: index_name,
                columns: vec![],
                unique: row.try_get(3)?,
                plain: true,
            });
        }
        let idx = table.indexes.last_mut().ok_or(Error::Internal)?;
        idx.plain &= row.try_get::<bool>(4)?;
        if let Some(col) = row.try_get::<Option<String>>(2)? {
            idx.columns.push(col);
        } else {
            idx.plain = false;
        }
    }
    let mut previous = None;
    for row in db::query(queries.references).fetch_all(&mut *conn).await? {
        let name: String = row.try_get(0)?;
        let Some(table) = tables.get_mut(&name).filter(|t| t.base_table) else {
            continue;
        };
        let key = (name, row.try_get::<String>(1)?);
        if previous.as_ref() != Some(&key) {
            previous = Some(key);
            table.references.push(ForeignKey {
                columns: vec![],
                target: row.try_get(3)?,
                target_columns: vec![],
                on_delete: row.try_get(5)?,
                on_update: row.try_get(6)?,
                external: row.try_get(7)?,
            });
        }
        let reference = table.references.last_mut().ok_or(Error::Internal)?;
        reference.columns.push(row.try_get(2)?);
        reference
            .target_columns
            .push(row.try_get::<Option<String>>(4)?.unwrap_or_default());
    }
    if dialect == Dialect::Sqlite {
        // REFERENCES parent (without a column list) means the declared
        // primary key in its key order, not necessarily a column named id.
        let mut primary = BTreeMap::new();
        for (name, table) in &tables {
            let mut key = table
                .columns
                .iter()
                .filter_map(|c| c.primary_key.map(|n| (n, &c.name)))
                .collect::<Vec<_>>();
            key.sort_unstable_by_key(|(n, _)| *n);
            primary.insert(
                name.clone(),
                key.into_iter().map(|(_, s)| s.clone()).collect::<Vec<_>>(),
            );
        }
        for fk in tables.values_mut().flat_map(|t| &mut t.references) {
            if fk.target_columns.iter().all(String::is_empty)
                && let Some(pk) = primary.get(&fk.target)
                && pk.len() == fk.columns.len()
            {
                fk.target_columns.clone_from(pk);
            }
        }
    }
    Ok(tables)
}
