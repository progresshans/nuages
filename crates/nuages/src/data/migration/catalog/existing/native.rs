//! A native mapping is a terminal read plan. The application never gets
//! a raw Transaction on which it could bypass conversion or perform DDL.
use super::{Existing, ExistingComparison};
use crate::{
    Date, Error, Result, UtcDateTime,
    data::{Column, Field, Kind, Model, Page, Query, QueryPlan, Row, catalog, decimal, query},
    db::{Conn, Dialect, Statement},
};
use std::{collections::BTreeMap, marker::PhantomData};

/// A typed, read-only view of one external model with server-native fields.
/// Construct with [Existing::native] or [Existing::native_partial]. Bind
/// predicates with ordinary model columns. Relations and writes are excluded.
#[must_use]
pub struct NativeRead<'a, M> {
    tables: Existing<'a>,
    fields: Vec<(&'static Field, bool)>,
    marker: PhantomData<fn() -> M>,
}

impl<'a> Existing<'a> {
    /// Require the complete external table. Every converted column must be
    /// explicitly selected using [NativeRead::column] or [NativeRead::assume_utc].
    pub fn native<M: Model>(self) -> NativeRead<'a, M> {
        NativeRead::new(self.include::<M>(false))
    }

    /// Permit additional non-key columns on this table only, as in [Self::partial].
    pub fn native_partial<M: Model>(self) -> NativeRead<'a, M> {
        NativeRead::new(self.include::<M>(true))
    }
}

impl<'a, M: Model> NativeRead<'a, M> {
    fn new(tables: Existing<'a>) -> Self {
        Self {
            tables,
            fields: vec![],
            marker: PhantomData,
        }
    }

    /// Opt a logical field into its native database representation. UTC
    /// instants require PostgreSQL timestamptz or MySQL TIMESTAMP. Native
    /// PostgreSQL UUIDs map to UuidKey or canonical hyphenated String values.
    pub fn column<T>(mut self, field: Column<M, T>) -> Self {
        self.fields.push((field.field(), false));
        self
    }

    /// Declare that a timestamp WITHOUT a zone already represents UTC.
    /// Only PostgreSQL timestamp and MySQL DATETIME are accepted here.
    pub fn assume_utc<T>(mut self, field: Column<M, T>) -> Self {
        self.fields.push((field.field(), true));
        self
    }

    fn layout(&self) -> Result<Layout> {
        if self.fields.is_empty() {
            return Err(Error::Invalid("select a native column"));
        }
        // This interface has no actor, membership admission or raw scope API.
        if M::SCOPE.is_some() {
            return Err(Error::Forbidden);
        }
        let mut fields = BTreeMap::new();
        for &(field, assume_utc) in &self.fields {
            let field = query::registered::<M>(field)?;
            let encoding = Adapter::for_field(field, assume_utc)?;
            if fields.insert(field.column, encoding).is_some() {
                return Err(Error::Invalid("duplicate native mapping"));
            }
        }
        Ok(Layout {
            table: M::TABLE,
            fields,
        })
    }

    /// Compare metadata only. A read repeats this check inside its snapshot.
    pub async fn compare(&self) -> Result<ExistingComparison> {
        let layout = self.layout()?;
        self.tables
            .snapshot(Some(&layout), async |_, report| Ok(report))
            .await
    }

    async fn execute<T>(
        &self,
        query: &Query<M>,
        page: Option<(u32, u32)>,
        run: impl AsyncFnOnce(&mut Conn, Statement) -> Result<T>,
    ) -> Result<T> {
        let layout = self.layout()?;
        self.tables
            .snapshot(Some(&layout), async |tx, report| {
                if !report.is_compatible() {
                    return Err(Error::Schema(report.differences.join(". ")));
                }
                let prepared = tx.prepare(query)?;
                let conn = tx.connection_mut();
                let dialect = conn.dialect();
                let columns = layout.projection::<M>(dialect)?;
                let statement = prepared.native_rows(dialect, columns, page)?;
                run(conn, statement).await
            })
            .await
    }

    /// Read all matching rows in query order. Prefer [Self::page] or
    /// [Self::stream] for a large input.
    pub async fn all(&self, query: &Query<M>) -> Result<Vec<M>> {
        self.execute(query, None, async |conn, sql| {
            sql.collect_rows(conn, |row| self.decode(&Row(row))).await
        })
        .await
    }

    /// Load a numbered page and one lookahead row on the same snapshot.
    pub async fn page(&self, query: &Query<M>, number: u32, size: u32) -> Result<Page<M>> {
        self.execute(query, Some((number, size)), async |conn, sql| {
            query::decode_page(sql.fetch_all(conn).await?, number, size, |row| {
                self.decode(row)
            })
        })
        .await
    }

    /// Visit rows sequentially while the read snapshot remains open.
    pub async fn stream<F: Future<Output = Result<()>>>(
        &self,
        query: &Query<M>,
        visit: impl FnMut(M) -> F,
    ) -> Result<u64> {
        self.execute(query, None, async |conn, sql| {
            sql.stream(conn, |row| self.decode(&Row(row)), visit).await
        })
        .await
    }

    /// Inspect the actual page plan. A native conversion in a predicate can
    /// prevent the optimizer from using a plain index on the source column.
    pub async fn explain_page(
        &self,
        query: &Query<M>,
        number: u32,
        size: u32,
    ) -> Result<QueryPlan> {
        self.execute(query, Some((number, size)), async |conn, sql| {
            sql.explain(conn).await
        })
        .await
    }

    fn decode(&self, row: &Row) -> Result<M> {
        M::decode(row).map_err(|err| {
            // Only revisit individual decoders on failure. Never include row
            // contents in the diagnostic.
            for (field, read) in M::FIELDS.iter().zip(M::COLUMN_READERS) {
                if self.fields.iter().any(|(f, _)| f.column == field.column)
                    && read(row, field.column).is_err()
                {
                    return Error::Schema(format!(
                        "{}.{}: invalid native value for {:?}",
                        M::TABLE,
                        field.column,
                        field.kind
                    ));
                }
            }
            err
        })
    }
}

pub(super) struct Layout {
    pub(super) table: &'static str,
    pub(super) fields: BTreeMap<&'static str, Adapter>,
}

impl Layout {
    fn projection<M: Model>(&self, dialect: Dialect) -> Result<String> {
        let mut columns = Vec::with_capacity(M::FIELDS.len());
        for field in M::FIELDS {
            let alias = query::ident(field.column);
            let source = format!("native_source.{alias}");
            let value = match self.fields.get(field.column) {
                Some(adapter) => adapter.convert(dialect, &source)?,
                None => source,
            };
            columns.push(format!("{value} AS {alias}"));
        }
        Ok(columns.join(", "))
    }
}

#[derive(Clone, Copy)]
pub(super) enum Adapter {
    Flag,
    Uuid,
    Date,
    Time,
    Instant,
    NaiveUtc,
    Decimal(u8, u8),
    Json,
}

impl Adapter {
    fn for_field(field: &Field, assume_utc: bool) -> Result<Self> {
        if assume_utc && field.kind != Kind::UtcDateTime {
            return Err(Error::Invalid("assume_utc requires UtcDateTime"));
        }
        Ok(match field.kind {
            Kind::Bool => Self::Flag,
            Kind::UuidKey => Self::Uuid,
            Kind::Text if field.max_len.is_none_or(|limit| limit >= 36) => Self::Uuid,
            Kind::Date => Self::Date,
            Kind::LocalTime => Self::Time,
            Kind::UtcDateTime if assume_utc => Self::NaiveUtc,
            Kind::UtcDateTime => Self::Instant,
            Kind::Decimal { precision, scale } => {
                decimal::limit(precision, scale)?;
                Self::Decimal(precision, scale)
            }
            Kind::Document => Self::Json,
            _ => {
                return Err(Error::Schema(format!(
                    "{}: unsupported native logical field",
                    field.name
                )));
            }
        })
    }

    pub(super) fn check(
        self,
        dialect: Dialect,
        column: &catalog::Column,
    ) -> std::result::Result<(), String> {
        use Adapter::*;
        use Dialect::*;
        let kind = column.data_type.as_str();
        let fits = match (dialect, self) {
            (Sqlite, _) => return Err("native mappings require PostgreSQL or MySQL".into()),
            (Postgres, Flag) => kind == "boolean",
            (MySql, Flag) => kind == "tinyint" && column.declared == "tinyint(1)",
            (Postgres, Uuid) => kind == "uuid",
            (MySql, Uuid) => return Err("native UUID needs PostgreSQL uuid".into()),
            (_, Date) => kind == "date",
            (_, Time) => kind == "time",
            (Postgres, Instant) => kind == "timestamptz",
            (MySql, Instant) => kind == "timestamp",
            (Postgres, NaiveUtc) => kind == "timestamp",
            (MySql, NaiveUtc) => kind == "datetime",
            (engine, Decimal(p, s)) => {
                let base = if engine == Postgres {
                    "numeric"
                } else {
                    "decimal"
                };
                let expected = format!("{base}({p},{s})");
                let actual = catalog::inspection::storage(column);
                if kind != base || actual != expected {
                    return Err(format!("expected exactly {expected}, found {actual}"));
                }
                true
            }
            (Postgres, Json) => matches!(kind, "json" | "jsonb"),
            (MySql, Json) => kind == "json",
        };
        if !fits {
            let expected = match self {
                Flag => "PostgreSQL boolean or MySQL TINYINT(1)",
                Uuid => "PostgreSQL uuid",
                Date => "date",
                Time => "time without time zone",
                Instant => {
                    "PostgreSQL timestamptz or MySQL TIMESTAMP. For a zone-free UTC value declare assume_utc"
                }
                NaiveUtc => "PostgreSQL timestamp without time zone or MySQL DATETIME",
                Json => "json or PostgreSQL jsonb",
                Decimal(..) => unreachable!(),
            };
            return Err(format!(
                "expected {expected}, found {}",
                catalog::inspection::storage(column)
            ));
        }
        Ok(())
    }

    // Conversion is exact for the checked physical type. Generate no SQL
    // from the server's type spelling or the contents of an application row.
    fn convert(self, dialect: Dialect, value: &str) -> Result<String> {
        use Adapter::*;
        use Dialect::*;
        Ok(match (dialect, self) {
            (Postgres, Flag) => format!("CAST({value} AS INTEGER)"),
            (Postgres, Uuid) => format!("CAST({value} AS TEXT) COLLATE \"C\""),
            (Postgres, Date) => format!("({value} - DATE '1970-01-01')"),
            (Postgres, Time | Instant | NaiveUtc) => {
                format!("CAST(EXTRACT(EPOCH FROM {value}) * 1000000 AS BIGINT)")
            }
            (Postgres, Json) => format!("CAST({value} AS TEXT)"),
            (MySql, Flag) => format!("CAST({value} AS SIGNED)"),
            // MySQL 8.4 TIME_TO_SEC drops the fractional part. A fixed
            // anchor preserves microseconds and the sign of negative times,
            // which the ordinary LocalTime decoder rejects as out of range.
            (MySql, Time) => format!(
                "CAST(TIMESTAMPDIFF(MICROSECOND, TIMESTAMP '2000-01-01 00:00:00', ADDTIME(TIMESTAMP '2000-01-01 00:00:00', {value})) AS SIGNED)"
            ),
            (MySql, Date) => mysql_temporal(value, false),
            (MySql, Instant | NaiveUtc) => mysql_temporal(value, true),
            (MySql, Json) => format!("CAST({value} AS CHAR CHARACTER SET utf8mb4)"),
            (Postgres | MySql, Decimal(_, scale)) => {
                let ty = if dialect == Postgres {
                    "BIGINT"
                } else {
                    "SIGNED"
                };
                let units = 10_i64.pow(u32::from(scale));
                format!("CAST({value} * {units} AS {ty})")
            }
            _ => return Err(Error::Invalid("unsupported native projection")),
        })
    }
}

// Historical MySQL tables may contain incomplete or impossible dates.
// A failed DATEDIFF must never masquerade as a real SQL NULL. Check the
// round trip before emitting units, and use an out-of-range value to
// reject invalid rows in the normal Date/UtcDateTime decoder.
fn mysql_temporal(value: &str, instant: bool) -> String {
    let (unit, epoch, minimum) = if instant {
        (
            "MICROSECOND",
            "TIMESTAMP '1970-01-01 00:00:00'",
            UtcDateTime::MIN_RAW,
        )
    } else {
        ("DAY", "DATE '1970-01-01'", Date::MIN_RAW)
    };
    let delta = format!("TIMESTAMPDIFF({unit}, {epoch}, {value})");
    format!(
        "CAST(CASE WHEN {value} IS NULL THEN NULL WHEN TIMESTAMPADD({unit}, {delta}, {epoch}) = {value} THEN {delta} ELSE {} END AS SIGNED)",
        minimum - 1
    )
}
