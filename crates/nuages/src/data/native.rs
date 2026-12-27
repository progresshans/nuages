//! SQL boundary between the model's stable units and opt-in native columns.
//! Comparisons and ordering use the physical column directly. Projections,
//! calculations and historical data programs consume the ordinary units.
use super::{Field, Kind};
use crate::{
    Error, Result,
    db::{Dialect, Statement},
};

impl Field {
    pub(super) fn expression(&self, driver: Dialect, level: usize) -> String {
        let column = format!("q{level}.{}", super::query::ident(self.column));
        if self.native && driver != Dialect::Sqlite {
            read(driver, self.kind, &column)
        } else {
            column
        }
    }

    pub(super) fn projected(&self, driver: Dialect, prefix: &str) -> String {
        let name = super::query::ident(self.column);
        let source = format!("{prefix}{name}");
        if self.native && driver != Dialect::Sqlite {
            format!("{} AS {name}", read(driver, self.kind, &source))
        } else {
            source
        }
    }
}

/// The documented lower bound of MySQL DATE and DATETIME is 1000-01-01.
/// Never reinterpret a rejected value as NULL on a nullable column.
pub(super) fn validate_raw(driver: Dialect, kind: Kind, value: i64) -> Result<()> {
    const MYSQL_MIN_DAY: i64 = -354_285;
    if driver == Dialect::MySql
        && match kind {
            Kind::Date => value < MYSQL_MIN_DAY,
            Kind::UtcDateTime => value < MYSQL_MIN_DAY * super::calendar::MICROS_PER_DAY,
            _ => false,
        }
    {
        return Err(Error::Invalid("native MySQL date before year 1000"));
    }
    Ok(())
}

/// PostgreSQL 16 and 17 do not define MIN or MAX on UUID. The fixed
/// lowercase spelling has the same order as its bytes in the C collation.
pub(super) fn aggregate_key(driver: Dialect, native: bool) -> &'static str {
    if native && driver == Dialect::Postgres {
        "CAST(id AS TEXT) COLLATE \"C\""
    } else {
        "id"
    }
}

/// PostgreSQL jsonb cannot represent an embedded zero in a key or
/// string. MySQL's JSON text parser routes fractional and very large
/// numbers through DOUBLE. Reject values whose precision is not guaranteed
/// instead of changing the default lossless JsonDocument codec.
pub(super) fn validate_document(
    driver: Dialect,
    document: &super::JsonDocument,
) -> std::result::Result<(), &'static str> {
    use serde_json::Value;
    fn check(value: &Value, driver: Dialect) -> std::result::Result<(), &'static str> {
        let string = |s: &str| {
            if driver == Dialect::Postgres && s.contains('\0') {
                Err("jsonb_zero_character")
            } else {
                Ok(())
            }
        };
        match value {
            Value::Object(object) => object.iter().try_for_each(|(k, v)| {
                string(k)?;
                check(v, driver)
            }),
            Value::Array(items) => items.iter().try_for_each(|v| check(v, driver)),
            Value::String(s) => string(s),
            Value::Number(n) if driver == Dialect::MySql && !n.is_i64() && !n.is_u64() => {
                Err("mysql_json_requires_integer")
            }
            _ => Ok(()),
        }
    }
    if driver == Dialect::Sqlite {
        Ok(())
    } else {
        check(document.as_value(), driver)
    }
}

/// Extract microseconds with integer/numeric operations. In particular,
/// UNIX_TIMESTAMP has a limited domain and TIMESTAMP + floating point
/// epoch seconds loses low digits at the far ends of a calendar.
pub(super) fn read(driver: Dialect, kind: Kind, col: &str) -> String {
    use Dialect::*;
    use Kind::*;
    match (driver, kind) {
        (Postgres, UuidKey | UuidRef) => format!("CAST({col} AS TEXT) COLLATE \"C\""),
        (Postgres, Document) => format!("CAST({col} AS TEXT)"),
        (MySql, Document) => format!("CAST({col} AS CHAR CHARACTER SET utf8mb4)"),
        (Postgres, Bool) => format!("CAST(CAST({col} AS INTEGER) AS BIGINT)"),
        (Postgres, Date) => format!("CAST(({col} - DATE '1970-01-01') AS BIGINT)"),
        (Postgres, LocalTime | UtcDateTime) => {
            format!("CAST(EXTRACT(EPOCH FROM {col}) * 1000000 AS BIGINT)")
        }
        (MySql, Bool) => format!("CAST({col} AS SIGNED)"),
        (MySql, Date) => mysql_temporal(col, false),
        (MySql, UtcDateTime) => mysql_temporal(col, true),
        // TIME_TO_SEC on MySQL 8.4 loses fractions. A fixed date retains
        // sub-seconds and the sign of invalid negative durations.
        (MySql, LocalTime) => format!(
            "CAST(TIMESTAMPDIFF(MICROSECOND, TIMESTAMP '2000-01-01 00:00:00', ADDTIME(TIMESTAMP '2000-01-01 00:00:00', {col})) AS SIGNED)"
        ),
        (Postgres | MySql, Decimal { scale, .. }) => {
            let ty = if driver == Postgres {
                "BIGINT"
            } else {
                "SIGNED"
            };
            let factor = 10_i64.pow(u32::from(scale));
            format!("CAST({col} * {factor} AS {ty})")
        }
        _ => col.to_owned(),
    }
}

/// Render the source exactly once, keeping its bind order, including NULL.
/// Use for writes and bounds. Only the value is converted for an indexed
/// equality/range predicate. The column and every index remain native.
pub(super) fn store(
    stmt: &mut Statement,
    driver: Dialect,
    kind: Kind,
    native: bool,
    emit: impl FnOnce(&mut Statement) -> Result<()>,
) -> Result<()> {
    use Dialect::*;
    use Kind::*;
    if !native || driver == Sqlite {
        return emit(stmt);
    }
    let (prefix, suffix) = match (driver, kind) {
        (Postgres, UuidKey | UuidRef) => ("CAST(", " AS UUID)"),
        (MySql, UuidKey | UuidRef) => return emit(stmt),
        (Postgres, Document) => ("CAST(", " AS JSONB)"),
        (MySql, Document) => ("CAST(", " AS JSON)"),
        (Postgres, Bool) => ("(", " <> 0)"),
        (MySql, Bool) => ("CAST(", " AS SIGNED)"),
        (Postgres, Date) => ("(DATE '1970-01-01' + CAST(", " AS INTEGER))"),
        // PostgreSQL parses an integer INTERVAL field as a signed int64.
        // Never multiply a full epoch by a floating point interval.
        (Postgres, LocalTime) => (
            "(TIME '00:00:00' + CAST(CAST(",
            " AS TEXT) || ' microseconds' AS INTERVAL))",
        ),
        (Postgres, UtcDateTime) => (
            "(TIMESTAMPTZ '1970-01-01 00:00:00+00' + CAST(CAST(",
            " AS TEXT) || ' microseconds' AS INTERVAL))",
        ),
        (MySql, Date) => ("TIMESTAMPADD(DAY, CAST(", " AS SIGNED), DATE '1970-01-01')"),
        (MySql, LocalTime) => (
            "CAST(TIMESTAMPADD(MICROSECOND, CAST(",
            " AS SIGNED), TIMESTAMP '2000-01-01 00:00:00') AS TIME(6))",
        ),
        (MySql, UtcDateTime) => (
            "TIMESTAMPADD(MICROSECOND, CAST(",
            " AS SIGNED), TIMESTAMP '1970-01-01 00:00:00')",
        ),
        (Postgres | MySql, Decimal { scale, .. }) => {
            // MySQL DECIMAL division depends on div_precision_increment.
            // Multiply by a fixed-point literal to preserve every digit.
            stmt.push("(CAST(");
            emit(stmt)?;
            stmt.push(" AS DECIMAL(20,0))");
            if scale != 0 {
                stmt.push(format!(" * 0.{}1", "0".repeat(usize::from(scale - 1))));
            }
            stmt.push(")");
            return Ok(());
        }
        _ => return Err(Error::Invalid("unsupported native column")),
    };
    stmt.push(prefix);
    emit(stmt)?;
    stmt.push(suffix);
    Ok(())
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
            super::UtcDateTime::MIN_RAW,
        )
    } else {
        ("DAY", "DATE '1970-01-01'", super::Date::MIN_RAW)
    };
    let delta = format!("TIMESTAMPDIFF({unit}, {epoch}, {value})");
    format!(
        "CAST(CASE WHEN {value} IS NULL THEN NULL WHEN TIMESTAMPADD({unit}, {delta}, {epoch}) = {value} THEN {delta} ELSE {} END AS SIGNED)",
        minimum - 1
    )
}
