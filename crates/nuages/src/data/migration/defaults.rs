//! Values here come from typed declarations in the immutable snapshots.
//! A database default must be part of DDL, where bind arguments aren't legal.
use super::schema::Column;
use crate::{
    Error, Result,
    data::{Kind, LiteralDefault},
    db::Dialect,
};

impl Column {
    pub(super) fn validate_default(&self, table: &str) -> Result<()> {
        let invalid =
            |why: &str| Error::Schema(format!("invalid default on {table}.{}: {why}", self.name));
        match (self.kind, self.default, &self.literal_default) {
            (_, None, None) | (Kind::Bool, Some(_), None) => Ok(()),
            (Kind::UtcDateTime, None, Some(LiteralDefault::Now)) => Ok(()),
            (Kind::Integer, None, Some(LiteralDefault::Integer(value))) => {
                if self.min.is_some_and(|min| *value < min) {
                    return Err(invalid("below the minimum"));
                }
                Ok(())
            }
            (Kind::Text, None, Some(LiteralDefault::Text(text))) => {
                if text.contains('\0') {
                    return Err(invalid("text contains NUL"));
                }
                if self
                    .max_len
                    .is_some_and(|limit| text.chars().count() > limit)
                {
                    return Err(invalid("text exceeds max_len"));
                }
                Ok(())
            }
            _ => Err(invalid("expected one literal matching the column type")),
        }
    }

    pub(super) fn default_sql(&self, dialect: Dialect) -> Option<String> {
        match &self.literal_default {
            None if self.native && dialect == Dialect::Postgres => {
                self.default.map(|value| value.to_string())
            }
            None => self.default.map(|value| i64::from(value).to_string()),
            Some(LiteralDefault::Now) => Some(match dialect {
                // SQLite's clock is millisecond precision. Build exact integer
                // microseconds without a floating-point Julian date round trip.
                Dialect::Sqlite => "(CAST(strftime('%s','now') AS INTEGER) * 1000000 + CAST(substr(strftime('%f','now'),4,3) AS INTEGER) * 1000)",
                Dialect::Postgres if self.native => "statement_timestamp()",
                Dialect::Postgres => "(CAST(EXTRACT(EPOCH FROM statement_timestamp()) * 1000000 AS BIGINT))",
                Dialect::MySql if self.native => "(UTC_TIMESTAMP(6))",
                Dialect::MySql => "(TIMESTAMPDIFF(MICROSECOND,19700101000000,UTC_TIMESTAMP(6)))",
            }.to_owned()),
            Some(LiteralDefault::Integer(value)) => Some(value.to_string()),
            Some(LiteralDefault::Text(text)) => Some(match dialect {
                Dialect::Sqlite => format!("'{}'", text.replace('\'', "''")),
                // Explicit escape syntax is independent of standard_conforming_strings.
                Dialect::Postgres => {
                    format!("E'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
                }
                // InnoDB requires an expression for LONGTEXT defaults. Hex
                // also makes quoting independent of NO_BACKSLASH_ESCAPES.
                Dialect::MySql => format!("(CONVERT(X'{}' USING utf8mb4))", hex::encode(text)),
            }),
        }
    }

    #[cfg(feature = "mysql")]
    pub(super) fn mysql_default_matches(&self, meta: &serde_json::Value) -> bool {
        match &self.literal_default {
            Some(LiteralDefault::Now) => {
                let expected = if self.native {
                    "utc_timestamp(6)"
                } else {
                    "timestampdiff(microsecond,19700101000000,utc_timestamp(6))"
                };
                meta[5] == "DEFAULT_GENERATED"
                    && meta[3]
                        .as_str()
                        .is_some_and(|s| s.replace(' ', "").eq_ignore_ascii_case(expected))
            }
            Some(LiteralDefault::Text(text)) => {
                // MySQL 8.4 reprints nonempty hex strings as 0x..., but
                // retains the two quotes for an empty binary literal.
                meta[5] == "DEFAULT_GENERATED"
                    && if text.is_empty() {
                        meta[3] == r"convert(X\'\' using utf8mb4)"
                            || meta[3] == "convert(X'' using utf8mb4)"
                    } else {
                        meta[3] == format!("convert(0x{} using utf8mb4)", hex::encode(text))
                    }
            }
            _ => match self.default_sql(Dialect::MySql) {
                Some(value) => meta[3] == value,
                None => meta[3].is_null(),
            },
        }
    }
}
