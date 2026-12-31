//! A row outlives a statement. Only its migration snapshot determines the
//! meaning of each cell, including nullable references and decimal units.
use super::schema::Column;
use crate::{
    Error, Result,
    data::{Date, JsonDocument, Kind, LocalTime, ObjectId, Revision, UtcDateTime},
    db::{Row, Statement},
};
use std::collections::BTreeMap;

/// A historical database value. SQL NULL is distinct from a JSON document
/// containing `null`. A reference carries the same key kind as its target.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HistoricalValue {
    Null,
    Key(ObjectId),
    Text(String),
    Integer(i64),
    Binary(Vec<u8>),
    Float(f64),
    WideDecimal {
        scaled: i128,
        precision: u8,
        scale: u8,
    },
    Bool(bool),
    Date(Date),
    LocalTime(LocalTime),
    UtcDateTime(UtcDateTime),
    Decimal {
        scaled: i64,
        precision: u8,
        scale: u8,
    },
    Document(JsonDocument),
    /// The stable public JSON shape, paired with its original PostgreSQL type.
    Pg {
        kind: crate::data::PgType,
        value: serde_json::Value,
    },
    Revision(Revision),
}

impl HistoricalValue {
    pub(super) fn validate(&self, column: &Column) -> Result<()> {
        let valid = match (column.kind, self) {
            (_, Self::Null) => column.nullable,
            (Kind::Key | Kind::Ref, Self::Key(ObjectId::Integer(_)))
            | (Kind::UuidKey | Kind::UuidRef, Self::Key(ObjectId::Uuid(_)))
            | (Kind::Bool, Self::Bool(_))
            | (Kind::Date, Self::Date(_))
            | (Kind::LocalTime, Self::LocalTime(_))
            | (Kind::UtcDateTime, Self::UtcDateTime(_))
            | (Kind::Document, Self::Document(_))
            | (Kind::Revision, Self::Revision(_)) => true,
            (
                Kind::WideDecimal { precision, scale },
                Self::WideDecimal {
                    scaled,
                    precision: p,
                    scale: s,
                },
            ) if (precision, scale) == (*p, *s) => {
                crate::data::wide::encode(*scaled, precision, scale).is_ok()
            }
            (Kind::Pg(pg), Self::Pg { kind, value }) => {
                *kind == pg
                    && pg
                        .normalize(value.clone(), false)
                        .is_ok_and(|v| &v == value)
            }
            (Kind::Binary, Self::Binary(_)) => true,
            (Kind::Float, Self::Float(v)) => v.is_finite(),
            (Kind::Text, Self::Text(s)) => {
                !s.contains('\0') && column.max_len.is_none_or(|max| s.chars().count() <= max)
            }
            (Kind::Integer, Self::Integer(n)) => column.min.is_none_or(|min| *n >= min),
            (
                Kind::Decimal { precision, scale },
                Self::Decimal {
                    scaled,
                    precision: p,
                    scale: s,
                },
            ) if (precision, scale) == (*p, *s) => {
                let (min, max) = column.kind.encoded_range()?;
                (min..=max).contains(scaled)
            }
            _ => false,
        };
        if !valid {
            return Err(Error::Schema(format!(
                "value does not match historical column {} ({:?})",
                column.name, column.kind
            )));
        }
        Ok(())
    }

    pub(super) fn validate_storage(
        &self,
        driver: crate::db::Dialect,
        column: &Column,
    ) -> Result<()> {
        if column.native {
            let raw = match self {
                Self::Document(d) => {
                    return crate::data::native::validate_document(driver, d)
                        .map_err(Error::Invalid);
                }
                Self::Date(d) => d.raw(),
                Self::UtcDateTime(d) => d.raw(),
                _ => return Ok(()),
            };
            crate::data::native::validate_raw(driver, column.kind, raw)?;
        }
        Ok(())
    }

    pub(super) fn bind(
        &self,
        sql: &mut Statement,
        driver: crate::db::Dialect,
        column: &Column,
    ) -> Result<()> {
        self.validate(column)?;
        self.validate_storage(driver, column)?;
        crate::data::native::store(sql, driver, column.kind, column.native, |sql| {
            // PostgreSQL needs the correct parameter type even when it is NULL.
            match self {
                Self::Null
                    if matches!(
                        column.kind,
                        Kind::Text
                            | Kind::UuidRef
                            | Kind::Document
                            | Kind::WideDecimal { .. }
                            | Kind::Pg(_)
                    ) =>
                {
                    sql.push_bind(None::<String>)
                }
                Self::Null if column.kind == Kind::Binary => sql.push_bind(None::<Vec<u8>>),
                Self::Null if column.kind == Kind::Float => sql.push_bind(None::<f64>),
                Self::Binary(bytes) => sql.push_bind(bytes.as_slice()),
                Self::Float(v) => sql.push_bind(*v),
                Self::WideDecimal {
                    scaled,
                    precision,
                    scale,
                } => sql.push_bind(crate::data::wide::encode(*scaled, *precision, *scale)?),
                Self::Null => sql.push_bind(None::<i64>),
                Self::Key(ObjectId::Integer(key)) => sql.push_bind(key.get()),
                Self::Key(ObjectId::Uuid(key)) => sql.push_bind(key.to_string()),
                Self::Text(s) => sql.push_bind(s),
                Self::Integer(n) => sql.push_bind(*n),
                Self::Bool(b) => sql.push_bind(*b),
                Self::Date(d) => sql.push_bind(d.raw()),
                Self::LocalTime(t) => sql.push_bind(t.raw()),
                Self::UtcDateTime(t) => sql.push_bind(t.raw()),
                Self::Decimal { scaled, .. } => sql.push_bind(*scaled),
                Self::Document(doc) => sql.push_bind(doc.to_string()),
                Self::Pg { value, .. } => sql.push_bind(value.to_string()),
                Self::Revision(version) => sql.push_bind(version.get()),
            };
            Ok(())
        })
    }

    pub(super) fn read(row: &Row, position: usize, column: &Column) -> Result<Self> {
        let value = if row.is_null(position)? {
            Self::Null
        } else {
            match column.kind {
                Kind::Key | Kind::Ref => {
                    Self::Key(super::super::diagnostic_id(row, position, Kind::Key)?)
                }
                Kind::UuidKey | Kind::UuidRef => {
                    Self::Key(super::super::diagnostic_id(row, position, Kind::UuidKey)?)
                }
                Kind::Text => Self::Text(row.try_get(position)?),
                Kind::Integer => Self::Integer(row.try_get(position)?),
                Kind::Bool => Self::Bool(row.try_get(position)?),
                Kind::Date => Self::Date(Date::from_raw(row.try_get(position)?)?),
                Kind::LocalTime => Self::LocalTime(LocalTime::from_raw(row.try_get(position)?)?),
                Kind::UtcDateTime => {
                    Self::UtcDateTime(UtcDateTime::from_raw(row.try_get(position)?)?)
                }
                Kind::Decimal { precision, scale } => Self::Decimal {
                    scaled: row.try_get(position)?,
                    precision,
                    scale,
                },
                Kind::WideDecimal { precision, scale } => Self::WideDecimal {
                    scaled: crate::data::wide::decode(
                        &row.try_get::<String>(position)?,
                        precision,
                        scale,
                    )?,
                    precision,
                    scale,
                },
                Kind::Binary => Self::Binary(row.try_get(position)?),
                Kind::Float => Self::Float(row.try_get(position)?),
                Kind::Document => Self::Document(row.try_get::<String>(position)?.parse()?),
                Kind::Pg(kind) => Self::Pg {
                    kind,
                    value: kind.normalize(
                        serde_json::from_str(&row.try_get::<String>(position)?)?,
                        true,
                    )?,
                },
                Kind::Revision => Self::Revision(Revision::new(row.try_get(position)?)?),
            }
        };
        value.validate(column)?;
        Ok(value)
    }
}

/// One row of an explicitly registered historical model. Use the physical
/// names that were in the migration, including the `_id` suffix of references.
#[derive(Debug)]
pub struct HistoricalRow {
    id: ObjectId,
    cells: BTreeMap<String, (Kind, HistoricalValue)>,
}

impl HistoricalRow {
    pub(super) fn decode(row: Row, columns: &[Column]) -> Result<Self> {
        let mut cells = BTreeMap::new();
        for (i, column) in columns.iter().enumerate() {
            let value = HistoricalValue::read(&row, i, column).map_err(|_| Error::Storage)?;
            cells.insert(column.name.clone(), (column.kind, value));
        }
        let Some((_, HistoricalValue::Key(id))) = cells.get("id") else {
            return Err(Error::Storage);
        };
        Ok(Self { id: *id, cells })
    }

    pub fn id(&self) -> ObjectId {
        self.id
    }

    fn cell(&self, column: &str) -> Result<&(Kind, HistoricalValue)> {
        self.cells
            .get(column)
            .ok_or_else(|| Error::Schema(format!("unknown historical column {column}")))
    }

    pub fn get(&self, column: &str) -> Result<&HistoricalValue> {
        Ok(&self.cell(column)?.1)
    }

    pub fn text(&self, column: &str) -> Result<Option<&str>> {
        match self.cell(column)? {
            (Kind::Text, HistoricalValue::Text(value)) => Ok(Some(value)),
            (Kind::Text, HistoricalValue::Null) => Ok(None),
            _ => Err(Error::Schema(format!(
                "expected historical text at {column}"
            ))),
        }
    }

    pub fn integer(&self, column: &str) -> Result<Option<i64>> {
        match self.cell(column)? {
            (Kind::Integer, HistoricalValue::Integer(n)) => Ok(Some(*n)),
            (Kind::Integer, HistoricalValue::Null) => Ok(None),
            _ => Err(Error::Schema(format!(
                "expected a historical integer at {column}"
            ))),
        }
    }

    pub fn reference(&self, column: &str) -> Result<Option<ObjectId>> {
        match self.cell(column)? {
            (kind, HistoricalValue::Key(id)) if kind.is_ref() => Ok(Some(*id)),
            (kind, HistoricalValue::Null) if kind.is_ref() => Ok(None),
            _ => Err(Error::Schema(format!(
                "expected a historical reference at {column}"
            ))),
        }
    }
}
