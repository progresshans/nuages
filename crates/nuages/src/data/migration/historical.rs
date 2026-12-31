//! Historical data work uses the exact storage snapshot and transaction of
//! the migration. There is no application-model registry or pool here.
mod convert;
pub(super) use convert::Conversion;
mod values;
pub use values::{HistoricalRow, HistoricalValue};

use super::{
    Schema, Table, diagnostic_id,
    schema::{self, Column, ident},
};
use crate::{
    Error, Result,
    data::{Key, Kind, LiteralDefault, ObjectId, OnDelete, Revision, UuidKey},
    db::{self, Borrowed, Dialect, Statement},
};
use std::collections::BTreeSet;

/// One stored column, identified by its physical name in this snapshot.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct HistoricalField<'a> {
    pub name: &'a str,
    pub kind: Kind,
    pub native: bool,
    pub nullable: bool,
    pub generated: bool,
    /// Uniqueness of this column alone, including the primary key.
    pub unique: bool,
    pub default: Option<HistoricalValue>,
    pub min: Option<i64>,
    pub max_len: Option<usize>,
    /// Physical target table. Use [Historical::related_model] for its model label.
    pub target: Option<&'a str>,
    pub on_delete: Option<OnDelete>,
    pub scope: bool,
}

/// A trusted data migration's access to its declared historical models.
///
/// Use exact model labels and stored column names. Operations share the
/// runner's transaction. Return errors to the runner to roll it back.
/// No request policy, tenant filtering, version increment or application
/// hook is applied. Database constraints still apply.
pub struct Historical<'conn> {
    connection: Borrowed<'conn>,
    schema: &'conn Schema,
    models: &'conn [String],
}

impl<'conn> Historical<'conn> {
    #[cfg(feature = "sqlite")]
    pub(super) fn sqlite(
        conn: &'conn mut sqlx::SqliteConnection,
        schema: &'conn Schema,
        models: &'conn [String],
    ) -> Self {
        Self {
            connection: Borrowed::Sqlite(conn),
            schema,
            models,
        }
    }
    #[cfg(feature = "postgres")]
    pub(super) fn postgres(
        conn: &'conn mut sqlx::PgConnection,
        schema: &'conn Schema,
        models: &'conn [String],
    ) -> Self {
        Self {
            connection: Borrowed::Postgres(conn),
            schema,
            models,
        }
    }
    #[cfg(feature = "mysql")]
    pub(super) fn mysql(
        conn: &'conn mut sqlx::MySqlConnection,
        schema: &'conn Schema,
        models: &'conn [String],
    ) -> Self {
        Self {
            connection: Borrowed::MySql(conn),
            schema,
            models,
        }
    }

    fn model(&self, label: &str) -> Result<&'conn Table> {
        if !self.models.iter().any(|name| name == label) {
            return Err(Error::Forbidden);
        }
        let table = self
            .schema
            .models
            .get(label)
            .ok_or_else(|| Error::Schema(format!("unknown historical model {label}")))?;
        table.scalar_id()?;
        Ok(table)
    }

    /// Resolve a declared model label to the table used by this migration.
    pub fn table(&self, label: &str) -> Result<&'conn str> {
        Ok(&self.model(label)?.name)
    }

    pub fn field(&self, label: &str, column: &str) -> Result<HistoricalField<'conn>> {
        let table = self.model(label)?;
        let c = table.column(column)?;
        let default = match &c.literal_default {
            Some(LiteralDefault::Now) => None,
            Some(LiteralDefault::Integer(n)) => Some(HistoricalValue::Integer(*n)),
            Some(LiteralDefault::Text(s)) => Some(HistoricalValue::Text(s.clone())),
            None if c.kind == Kind::Revision => Some(HistoricalValue::Revision(Revision::INITIAL)),
            None => c.default.map(HistoricalValue::Bool),
        };
        Ok(HistoricalField {
            name: &c.name,
            kind: c.kind,
            native: c.native,
            nullable: c.nullable,
            generated: c.generated.is_some(),
            unique: c.kind.is_key()
                || c.unique
                || table
                    .unique
                    .iter()
                    .any(|key| matches!(key.as_slice(), [only] if only == column)),
            default,
            min: c.min,
            max_len: c.max_len,
            target: c.target.as_deref(),
            on_delete: c.on_delete,
            scope: table.scope.as_deref() == Some(column),
        })
    }

    /// Resolve a foreign key to another declared model. Module tables and
    /// models outside this migration's allowed list cannot be queried.
    pub fn related_model(&self, label: &str, column: &str) -> Result<&'conn str> {
        let target = self.model(label)?.column(column)?.target.as_deref();
        let name = self
            .schema
            .models
            .iter()
            .find_map(|(name, table)| (Some(table.name.as_str()) == target).then_some(name))
            .ok_or_else(|| {
                Error::Schema(format!("{label}.{column} has no historical model target"))
            })?;
        self.model(name)?;
        Ok(name)
    }

    /// Read up to `limit` rows ordered by the stored primary key. Pass the
    /// last row's ID for the next page. The first page starts at `None`.
    pub async fn page(
        &mut self,
        label: &str,
        after: Option<ObjectId>,
        limit: u32,
    ) -> Result<Vec<HistoricalRow>> {
        if limit == 0 {
            return Err(Error::Invalid("historical page size"));
        }
        let table = self.model(label)?;
        let mut sql = select(table, self.connection.dialect());
        if let Some(id) = after {
            sql.push(" WHERE \"id\" > ");
            HistoricalValue::Key(id).bind(
                &mut sql,
                self.connection.dialect(),
                table.column("id")?,
            )?;
        }
        sql.push(" ORDER BY \"id\" LIMIT ")
            .push_bind(i64::from(limit));
        sql.fetch_all(&mut self.connection)
            .await?
            .into_iter()
            .map(|row| HistoricalRow::decode(row, &table.columns))
            .collect()
    }

    pub async fn get(&mut self, label: &str, id: ObjectId) -> Result<HistoricalRow> {
        self.find(label, "id", HistoricalValue::Key(id))
            .await?
            .ok_or(Error::NotFound)
    }

    /// Match a stored value exactly. Multiple matches return [Error::Duplicate].
    /// SQL NULL uses IS NULL. Document equality is unsupported.
    pub async fn find(
        &mut self,
        label: &str,
        column: &str,
        value: HistoricalValue,
    ) -> Result<Option<HistoricalRow>> {
        let table = self.model(label)?;
        let field = table.column(column)?;
        let mut sql = select(table, self.connection.dialect());
        sql.push(" WHERE ").push(ident(&field.name));
        match value {
            HistoricalValue::Null if field.nullable => {
                sql.push(" IS NULL");
            }
            HistoricalValue::Document(_) => return Err(Error::Invalid("JSON document comparison")),
            _ => {
                sql.push(" = ");
                value.bind(&mut sql, self.connection.dialect(), field)?;
            }
        }
        sql.push(" LIMIT 2");
        let mut rows = sql.fetch_all(&mut self.connection).await?;
        if rows.len() > 1 {
            return Err(Error::Duplicate);
        }
        rows.pop()
            .map(|row| HistoricalRow::decode(row, &table.columns))
            .transpose()
    }

    /// Insert one row. Integer IDs come from the engine, UUIDs are generated
    /// before insertion, and omitted fields use their historical defaults.
    pub async fn insert(
        &mut self,
        label: &str,
        values: &[(&str, HistoricalValue)],
    ) -> Result<ObjectId> {
        let table = self.model(label)?;
        let key = table.column("id")?;
        let generated = match key.kind {
            Kind::Key => None,
            Kind::UuidKey => Some(ObjectId::Uuid(UuidKey::new_v4()?)),
            _ => return Err(Error::Schema(format!("invalid historical key on {label}"))),
        };
        let supplied = generated.map(HistoricalValue::Key);
        let mut fields = assignments(table, values, true)?;
        if let Some(id) = &supplied {
            fields.push((key, id));
        }

        let mysql = self.connection.dialect() == Dialect::MySql;
        let mut sql = db::query("INSERT INTO ");
        sql.push(ident(&table.name));
        if fields.is_empty() {
            sql.push(if mysql {
                " () VALUES ()"
            } else {
                " DEFAULT VALUES"
            });
        } else {
            sql.push(" (")
                .push(
                    fields
                        .iter()
                        .map(|(c, _)| ident(&c.name))
                        .collect::<Vec<_>>()
                        .join(","),
                )
                .push(") VALUES (");
            for (i, (field, value)) in fields.into_iter().enumerate() {
                if i > 0 {
                    sql.push(",");
                }
                value.bind(&mut sql, self.connection.dialect(), field)?;
            }
            sql.push(")");
        }
        if mysql {
            let outcome = sql.execute(&mut self.connection).await?;
            if outcome.rows_affected() != 1 {
                return Err(Error::Storage);
            }
            return match generated {
                Some(id) => Ok(id),
                None => Ok(ObjectId::Integer(Key::new(
                    outcome.last_insert_id().ok_or(Error::Storage)?,
                )?)),
            };
        }
        sql.push(" RETURNING \"id\"");
        diagnostic_id(&sql.fetch_one(&mut self.connection).await?, 0, key.kind)
    }

    /// Update only the supplied fields of one existing row. IDs and revision
    /// counters are immutable. A missing key returns [Error::NotFound].
    pub async fn update(
        &mut self,
        label: &str,
        id: ObjectId,
        values: &[(&str, HistoricalValue)],
    ) -> Result<()> {
        let table = self.model(label)?;
        let mut sql = db::query("UPDATE ");
        sql.push(ident(&table.name)).push(" SET ");
        for (i, (field, value)) in assignments(table, values, false)?.into_iter().enumerate() {
            if i > 0 {
                sql.push(",");
            }
            sql.push(ident(&field.name)).push(" = ");
            value.bind(&mut sql, self.connection.dialect(), field)?;
        }
        sql.push(" WHERE \"id\" = ");
        HistoricalValue::Key(id).bind(&mut sql, self.connection.dialect(), table.column("id")?)?;
        match sql.execute(&mut self.connection).await?.rows_affected() {
            1 => Ok(()),
            0 => Err(Error::NotFound),
            _ => Err(Error::Storage),
        }
    }
}

fn select(table: &Table, dialect: Dialect) -> Statement {
    let mut sql = db::query("SELECT ");
    sql.push(
        table
            .columns
            .iter()
            .map(|c| c.read_sql(dialect))
            .collect::<Vec<_>>()
            .join(","),
    )
    .push(" FROM ")
    .push(ident(&table.name));
    sql
}

fn assignments<'t, 'v>(
    table: &'t Table,
    values: &'v [(&str, HistoricalValue)],
    insert: bool,
) -> Result<Vec<(&'t Column, &'v HistoricalValue)>> {
    let mut seen = BTreeSet::new();
    let mut fields = Vec::with_capacity(values.len());
    for (name, value) in values {
        let column = table.column(name)?;
        if column.kind.is_key()
            || column.kind == Kind::Revision
            || column.generated.is_some()
            || !seen.insert(column.name.as_str())
        {
            return Err(Error::Schema(format!(
                "read-only or duplicate historical column {}.{name}",
                table.name
            )));
        }
        fields.push((column, value));
    }
    if insert {
        for field in &table.columns {
            if !field.kind.is_key()
                && field.kind != Kind::Revision
                && field.generated.is_none()
                && !field.nullable
                && field.default.is_none()
                && field.literal_default.is_none()
                && !seen.contains(field.name.as_str())
            {
                return Err(Error::Schema(format!(
                    "missing historical column {}.{}",
                    table.name, field.name
                )));
            }
        }
    } else if fields.is_empty() {
        return Err(Error::Schema("historical update has no assignments".into()));
    }
    Ok(fields)
}
