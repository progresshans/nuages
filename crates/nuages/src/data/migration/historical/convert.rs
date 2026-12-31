//! A built-in v7 operation with a read-only planning path. Every engine
//! shares historical codecs and exact unit math. An opt-in JSONB target
//! delegates document equivalence to the destination engine.
use super::{Column, Historical, HistoricalValue as Value, Table, diagnostic_id, ident};
use crate::{
    Date, Error, LocalTime, Result, UtcDateTime,
    data::{Kind, ObjectId, decimal},
    db,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::data::migration) struct Conversion {
    pub(in crate::data::migration) from: String,
    pub(in crate::data::migration) to: String,
}

impl Conversion {
    pub(in crate::data::migration) fn validate(&self, table: &Table) -> Result<()> {
        let source = table.column(&self.from)?;
        let target = table.column(&self.to)?;
        if self.from == self.to
            || !target.nullable
            || target.generated.is_some()
            || target.unique
            || table.unique.iter().flatten().any(|c| c == &self.to)
            || table.checks.iter().any(|c| c.uses(&self.to))
        {
            return Err(Error::Schema(format!(
                "{}.{} needs a separate nullable destination outside unique keys and model checks",
                table.name, self.to
            )));
        }
        use Kind::{Date, Decimal, Integer, LocalTime, Text, UtcDateTime};
        match (source.kind, target.kind) {
            (Kind::WideDecimal { .. }, _)
                if source.kind == target.kind && source.native != target.native =>
            {
                Ok(())
            }
            (Kind::Document, Kind::Document)
            | (Kind::Bool, Kind::Bool)
            | (Text, Text | Integer | Decimal { .. } | Date | LocalTime | UtcDateTime)
            | (Integer | Decimal { .. }, Text | Integer | Decimal { .. })
            | (Date | UtcDateTime, Text | Date | UtcDateTime)
            | (LocalTime, Text | LocalTime) => Ok(()),
            _ => Err(Error::Schema(format!(
                "unsupported conversion on {} from {} to {}",
                table.name, self.from, self.to
            ))),
        }
    }

    fn conflict(&self, label: &str, id: ObjectId, reason: &str) -> Error {
        Error::Schema(format!(
            "{label}.{} to {} at row id {id}: {reason}. Correct the row and retry the migration",
            self.from, self.to
        ))
    }

    pub(in crate::data::migration) async fn scan(
        &self,
        db: &mut Historical<'_>,
        label: &str,
        write: bool,
    ) -> Result<()> {
        let table = db.model(label)?;
        let key = table.scalar_id()?;
        let source = table.column(&self.from)?;
        let target = table.column(&self.to)?;
        let dialect = db.connection.dialect();
        let jsonb = jsonb_comparison(dialect, source, target);
        let select = format!(
            "SELECT id, {}, {}{} FROM {}",
            source.read_sql(dialect),
            target.read_sql(dialect),
            jsonb.as_deref().unwrap_or_default(),
            ident(&table.name)
        );
        let mut after = None;
        // Keep one keyset page in memory. Compare prefilled JSONB in the
        // same snapshot and statement, without one extra query per row.
        // The migration transaction owns all writes and the history row.
        const BATCH: i64 = 256;
        loop {
            let mut sql = db::query(select.clone());
            if let Some(id) = after {
                sql.push(" WHERE id > ");
                Value::Key(id).bind(&mut sql, dialect, key)?;
            }
            sql.push(" ORDER BY id LIMIT ").push_bind(BATCH);
            if write {
                sql.push(db.connection.dialect().for_update());
            }
            let rows = sql.fetch_all(&mut db.connection).await?;
            let end = rows.len() < BATCH as usize;
            for row in rows {
                let id = diagnostic_id(&row, 0, key.kind)?;
                after = Some(id);
                let input = Value::read(&row, 1, source)
                    .map_err(|_| self.conflict(label, id, "invalid source value"))?;
                let current = Value::read(&row, 2, target)
                    .map_err(|_| self.conflict(label, id, "invalid destination value"))?;
                let value =
                    exact(input, target).map_err(|reason| self.conflict(label, id, reason))?;
                value.validate_storage(dialect, target).map_err(|_| {
                    self.conflict(label, id, "value outside destination storage range")
                })?;
                let matches = if jsonb.is_some() {
                    row.try_get::<Option<bool>>(3)?.ok_or_else(|| {
                        self.conflict(label, id, "value outside destination storage range")
                    })?
                } else {
                    current == value
                };
                if matches {
                    continue;
                }
                if current != Value::Null {
                    return Err(self.conflict(
                        label,
                        id,
                        "destination already contains a different value",
                    ));
                }
                if write {
                    db.update(label, id, &[(&target.name, value)]).await?;
                }
            }
            if end {
                return Ok(());
            }
        }
    }
}

// JSONB can change the spelling of numbers at any depth. Compare using
// PostgreSQL's exact numeric semantics, keeping SQL NULL distinct from
// JSON null. A text destination retains the ordinary document comparison.
// PostgreSQL 16+ can check representability before casting a text source.
// CASE guards the cast even when the planner reorders WHERE conditions.
// An invalid source yields a NULL comparison, never a match or a write.
fn jsonb_comparison(driver: db::Dialect, from: &Column, to: &Column) -> Option<String> {
    if driver != db::Dialect::Postgres || !to.native || to.kind != Kind::Document {
        return None;
    }
    let source = ident(&from.name);
    let target = ident(&to.name);
    Some(if from.native {
        format!(", {source} IS NOT DISTINCT FROM {target}")
    } else {
        format!(
            ", CASE WHEN {source} IS NULL THEN {target} IS NULL \
             WHEN pg_catalog.pg_input_is_valid({source}, 'pg_catalog.jsonb') \
             THEN CAST({source} AS pg_catalog.jsonb) IS NOT DISTINCT FROM {target} \
             ELSE NULL END"
        )
    })
}

type Convert<T> = std::result::Result<T, &'static str>;

fn rescale(scaled: i64, from: u8, to: u8) -> Convert<i64> {
    // Snapshot validation caps decimal precision and scale at 18.
    let factor = 10_i64.pow(u32::from(to.abs_diff(from)));
    if to > from {
        scaled.checked_mul(factor).ok_or("decimal scale overflow")
    } else if scaled % factor != 0 {
        Err("conversion would discard fractional digits")
    } else {
        Ok(scaled / factor)
    }
}

fn exact(value: Value, target: &Column) -> Convert<Value> {
    use Kind as K;
    use Value as V;
    const DAY: i64 = LocalTime::MAX_RAW + 1;
    let result = match (value, target.kind) {
        (V::Null, _) => V::Null,
        (V::Bool(b), K::Bool) => V::Bool(b),
        (V::Document(d), K::Document) => V::Document(d),
        // The historical codec has already recovered the signed i128
        // units. Keep both parameters for the target's validation below.
        (value @ V::WideDecimal { .. }, K::WideDecimal { .. }) => value,
        (V::Integer(n), K::Integer) => V::Integer(n),
        (V::Text(s), K::Text) => V::Text(s),
        (V::Date(d), K::Date) => V::Date(d),
        (V::LocalTime(t), K::LocalTime) => V::LocalTime(t),
        (V::UtcDateTime(t), K::UtcDateTime) => V::UtcDateTime(t),
        (V::Integer(n), K::Text) => V::Text(n.to_string()),
        (V::Decimal { scaled, scale, .. }, K::Text) => {
            V::Text(decimal::Scaled(scaled, scale).to_string())
        }
        (V::Date(d), K::Text) => V::Text(d.to_string()),
        (V::LocalTime(t), K::Text) => V::Text(t.to_string()),
        (V::UtcDateTime(t), K::Text) => V::Text(t.to_string()),
        (V::Text(s), K::Integer) => {
            let n = s
                .parse::<i64>()
                .ok()
                .filter(|n| n.to_string() == s)
                .ok_or("expected a canonical signed integer")?;
            V::Integer(n)
        }
        (V::Text(s), K::Decimal { precision, scale }) => V::Decimal {
            scaled: decimal::parse_scaled(&s, precision, scale)
                .map_err(|_| "text does not fit the decimal precision and scale")?,
            precision,
            scale,
        },
        (V::Text(s), K::Date) => V::Date(s.parse().map_err(|_| "expected an ISO date")?),
        (V::Text(s), K::LocalTime) => V::LocalTime(s.parse().map_err(|_| "invalid local time")?),
        (V::Text(s), K::UtcDateTime) => V::UtcDateTime(
            s.parse()
                .map_err(|_| "expected a timestamp with an explicit UTC offset")?,
        ),
        (V::Date(d), K::UtcDateTime) => V::UtcDateTime(
            UtcDateTime::from_raw(d.raw() * DAY)
                .map_err(|_| "timestamp outside supported range")?,
        ),
        (V::UtcDateTime(t), K::Date) if t.raw() % DAY == 0 => {
            V::Date(Date::from_raw(t.raw() / DAY).map_err(|_| "date outside supported range")?)
        }
        (V::UtcDateTime(_), K::Date) => return Err("conversion would discard time of day in UTC"),
        (V::Integer(n), K::Decimal { precision, scale }) => V::Decimal {
            scaled: rescale(n, 0, scale)?,
            precision,
            scale,
        },
        (V::Decimal { scaled, scale, .. }, K::Integer) => V::Integer(rescale(scaled, scale, 0)?),
        (
            V::Decimal {
                scaled,
                scale: from,
                ..
            },
            K::Decimal { precision, scale },
        ) => V::Decimal {
            scaled: rescale(scaled, from, scale)?,
            precision,
            scale,
        },
        _ => return Err("unsupported historical conversion"),
    };
    result
        .validate(target)
        .map_err(|_| "value outside destination bounds")?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(kind: Kind) -> Column {
        Column {
            name: "destination".into(),
            kind,
            native: false,
            nullable: true,
            unique: false,
            default: None,
            literal_default: None,
            generated: None,
            max_len: None,
            db_comment: None,
            db_tablespace: None,
            min: None,
            target: None,
            on_delete: None,
        }
    }

    #[test]
    fn numbers_follow_the_model_codecs_and_never_round() {
        let integer = target(Kind::Integer);
        let decimal = target(Kind::Decimal {
            precision: 6,
            scale: 3,
        });
        let text = target(Kind::Text);
        let parse = |s: &str| exact(Value::Text(s.into()), &integer);
        for invalid in ["-0", "+1", "01", "2 ", "1.0", "9223372036854775808"] {
            assert!(parse(invalid).is_err());
        }
        for n in [i64::MIN, i64::MAX] {
            let formatted = exact(Value::Integer(n), &text).unwrap();
            assert_eq!(exact(formatted, &integer), Ok(Value::Integer(n)));
            assert!(exact(Value::Integer(n), &decimal).is_err());
        }
        let small = exact(Value::Text("-0.01".into()), &decimal).unwrap();
        assert_eq!(
            exact(small.clone(), &text),
            Ok(Value::Text("-0.010".into()))
        );
        assert!(exact(small, &integer).is_err());
        let whole = exact(Value::Integer(999), &decimal).unwrap();
        assert_eq!(exact(whole, &integer), Ok(Value::Integer(999)));
        assert!(exact(Value::Integer(1000), &decimal).is_err());
        let short = target(Kind::Decimal {
            precision: 2,
            scale: 1,
        });
        let amount = exact(Value::Text("9.9".into()), &short).unwrap();
        let expanded = exact(amount.clone(), &decimal).unwrap();
        assert_eq!(exact(expanded, &short), Ok(amount));
        let mut limited = text;
        limited.max_len = Some(1);
        assert!(exact(Value::Integer(-1), &limited).is_err());
        let mut positive = integer;
        positive.min = Some(1);
        assert!(exact(Value::Text("0".into()), &positive).is_err());
    }

    #[test]
    fn time_conversions_preserve_instants_or_reject_precision_loss() {
        let date = target(Kind::Date);
        let timestamp = target(Kind::UtcDateTime);
        let time = target(Kind::LocalTime);
        let text = target(Kind::Text);
        for day in ["0001-01-01", "1969-12-31", "2024-02-29", "9999-12-31"] {
            let value = exact(Value::Text(day.into()), &date).unwrap();
            let midnight = exact(value.clone(), &timestamp).unwrap();
            assert_eq!(exact(midnight, &date), Ok(value));
        }
        let before = exact(
            Value::Text("1970-01-01T08:59:59.999999+09:00".into()),
            &timestamp,
        )
        .unwrap();
        assert!(exact(before.clone(), &date).is_err());
        assert_eq!(
            exact(before, &text),
            Ok(Value::Text("1969-12-31T23:59:59.999999Z".into()))
        );
        let wall = exact(Value::Text("23:59:59.000001".into()), &time).unwrap();
        assert_eq!(
            exact(wall, &text),
            Ok(Value::Text("23:59:59.000001".into()))
        );
        assert!(exact(Value::Text("12:34:56.0000001".into()), &time).is_err());
        assert!(exact(Value::Text("2010-01-01T00:00:00".into()), &timestamp).is_err());
    }
}
