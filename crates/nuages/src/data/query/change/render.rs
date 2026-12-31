//! Compile a scalar in its actual query level, including correlated filters.
//! The declared Rust type decides the physical type of NULL parameters.
use super::*;

impl Node {
    pub(in crate::data::query) fn render(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
        kind: Kind,
    ) -> Result<()> {
        match self {
            Self::InvalidColumn => return Err(Error::Invalid("expression column")),
            Self::TextCall(call) => call.render(sql, dialect, level)?,
            Self::Function(call) => call.render(sql, dialect, level)?,
            Self::Literal(value) => {
                if let (Kind::Pg(pg), Scalar::Text(wire)) = (kind, value) {
                    if dialect != Dialect::Postgres {
                        return Err(Error::Schema(
                            crate::data::postgres::REQUIRES_POSTGRES.into(),
                        ));
                    }
                    sql.push_bind(pg.projected_literal(wire)?);
                } else if dialect == Dialect::MySql {
                    // An untyped parameter inside CASE or arithmetic can be
                    // inferred as a string or double in a prepared statement.
                    sql.push("CAST(");
                    bind_value(sql, kind, "expression", value)?;
                    sql.push(match kind {
                        Kind::Text
                        | Kind::UuidRef
                        | Kind::UuidKey
                        | Kind::Document
                        | Kind::WideDecimal { .. } => {
                            " AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_0900_bin"
                        }
                        Kind::Float => " AS DOUBLE)",
                        Kind::Binary => " AS BINARY)",
                        _ => " AS SIGNED)",
                    });
                } else {
                    bind_value(sql, kind, "expression", value)?;
                }
            }
            Self::Column(field) => {
                sql.push(field.expression(dialect, level));
            }
            Self::Number(input, source, op) => op.render(input, *source, sql, dialect, level)?,
            Self::Choose(test, yes, no) => {
                sql.push("CASE WHEN ");
                predicate(sql, dialect, None, test, level)?;
                sql.push(" THEN ");
                yes.render(sql, dialect, level, kind)?;
                sql.push(" ELSE ");
                no.render(sql, dialect, level, kind)?;
                sql.push(" END");
            }
            Self::Boolean(test) => {
                sql.push(if dialect == Dialect::Postgres {
                    "CAST(CAST("
                } else {
                    "CAST("
                });
                predicate(sql, dialect, None, test, level)?;
                sql.push(match dialect {
                    Dialect::Postgres => " AS INTEGER) AS BIGINT)",
                    Dialect::Sqlite => " AS INTEGER)",
                    Dialect::MySql => " AS SIGNED)",
                });
            }
            Self::NullIf(a, b) | Self::Coalesce(a, b) => {
                sql.push(if matches!(self, Self::NullIf(..)) {
                    "NULLIF("
                } else {
                    "COALESCE("
                });
                a.render(sql, dialect, level, kind)?;
                sql.push(", ");
                b.render(sql, dialect, level, kind)?;
                sql.push(")");
            }
            Self::JsonPath(path, operation) => path.render(*operation, sql, dialect, level)?,
            Self::Text(input) => {
                sql.push("CAST(");
                input.render(sql, dialect, level, Kind::Integer)?;
                sql.push(if dialect == Dialect::MySql {
                    " AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_0900_bin"
                } else {
                    " AS TEXT)"
                });
            }
            Self::TryInteger(input) => input.try_integer(sql, dialect, level)?,
            Self::Calendar(input, source, part) => {
                part.render(input, *source, sql, dialect, level)?
            }
            Self::Divide(a, operation, b) => {
                if dialect == Dialect::MySql {
                    // MySQL rejects nested correlated derived operands (1247),
                    // and its signed DIV overflows even on MIN / 1. DECIMAL
                    // holds the full dividend exactly and DIV yields a BIGINT.
                    // Derive the remainder from the checked quotient so that
                    // MIN % -1 also rejects the unrepresentable quotient.
                    let remainder = matches!(operation, Division::Remainder);
                    if remainder {
                        sql.push("(");
                        a.render(sql, dialect, level, Kind::Integer)?;
                        sql.push(" - ");
                    }
                    sql.push("(CAST(");
                    a.render(sql, dialect, level, Kind::Integer)?;
                    sql.push(" AS DECIMAL(20,0)) DIV NULLIF(");
                    b.render(sql, dialect, level, Kind::Integer)?;
                    sql.push(", 0))");
                    if remainder {
                        sql.push(" * (");
                        b.render(sql, dialect, level, Kind::Integer)?;
                        sql.push("))");
                    }
                    return Ok(());
                }
                // SQLite promotes MIN / -1 to REAL, while PostgreSQL can
                // return zero for MIN % -1. Check the same pair for both
                // operations and name each input once for nested expressions.
                sql.push(
                    "(SELECT CASE WHEN dividend = -9223372036854775808 AND divisor = -1 THEN ",
                );
                overflow(sql, dialect, level);
                sql.push(" ELSE dividend ")
                    .push(match operation {
                        Division::Remainder => "%",
                        Division::Quotient => "/",
                    })
                    .push(" NULLIF(divisor, 0) END FROM (SELECT ");
                a.render(sql, dialect, level, Kind::Integer)?;
                sql.push(" AS dividend, ");
                b.render(sql, dialect, level, Kind::Integer)?;
                sql.push(" AS divisor) AS operands)");
            }
            Self::Math(..) => {
                if let Kind::Decimal { .. } = kind {
                    // A fixed-scale expression must be representable even
                    // when used as a predicate rather than assigned.
                    let (min, max) = kind.encoded_range()?;
                    if dialect == Dialect::Sqlite {
                        // Cancellation can bring a promoted REAL back inside
                        // the decimal range after it lost precision. Name
                        // the result once so nesting doesn't copy operands.
                        sql.push(format!(
                            "(SELECT CASE WHEN typeof(units) = 'real' OR units NOT BETWEEN {min} AND {max} THEN "
                        ));
                        overflow(sql, dialect, level);
                        sql.push(" ELSE units END FROM (SELECT ");
                        self.arithmetic(sql, dialect, level, kind)?;
                        sql.push(" AS units))");
                        return Ok(());
                    }
                    sql.push("CASE WHEN ");
                    self.arithmetic(sql, dialect, level, kind)?;
                    sql.push(format!(" NOT BETWEEN {min} AND {max} THEN "));
                    overflow(sql, dialect, level);
                    sql.push(" ELSE ");
                    self.arithmetic(sql, dialect, level, kind)?;
                    sql.push(" END");
                } else if dialect == Dialect::Sqlite {
                    // SQLite promotes an out-of-range operation to REAL.
                    // Catch it before a cast, test or update could hide it.
                    sql.push("CASE WHEN typeof(");
                    self.arithmetic(sql, dialect, level, kind)?;
                    sql.push(") = 'real' THEN ");
                    overflow(sql, dialect, level);
                    sql.push(" ELSE ");
                    self.arithmetic(sql, dialect, level, kind)?;
                    sql.push(" END");
                } else {
                    self.arithmetic(sql, dialect, level, kind)?;
                }
            }
        }
        Ok(())
    }

    // Adjacent arithmetic nodes share one range check. If SQLite promotes
    // an integer to REAL, that type survives further +, - and * operations.
    fn arithmetic(&self, sql: &mut Sql, dialect: Dialect, level: usize, kind: Kind) -> Result<()> {
        if let Self::Math(a, op, b) = self {
            sql.push("(");
            a.arithmetic(sql, dialect, level, kind)?;
            sql.push(*op);
            b.arithmetic(sql, dialect, level, kind)?;
            sql.push(")");
            Ok(())
        } else {
            self.render(sql, dialect, level, kind)
        }
    }

    fn try_integer(&self, sql: &mut Sql, dialect: Dialect, level: usize) -> Result<()> {
        // Match a trailing sentinel so even a final newline is rejected.
        const INTEGER: &str = "^(0|-?[1-9][0-9]{0,18})x$";
        let text = |sql: &mut Sql| self.render(sql, dialect, level, Kind::Text);
        if dialect == Dialect::Sqlite {
            // SQLite clamps and accepts prefixes. A binary round trip
            // rejects those results, whitespace, leading zeros and -0.
            sql.push("CASE WHEN CAST(CAST(");
            text(sql)?;
            sql.push(" AS INTEGER) AS TEXT) = ");
            text(sql)?;
            sql.push(" COLLATE BINARY THEN CAST(");
            text(sql)?;
            sql.push(" AS INTEGER) END");
        } else if dialect == Dialect::Postgres {
            // Constant JSON lookups may be folded before a surrounding CASE
            // decides which branch to take. Only cast the captured digits
            // (or NULL), and narrow the numeric value after the range check.
            sql.push("(SELECT CAST(CASE WHEN n BETWEEN -9223372036854775808 AND 9223372036854775807 THEN n END AS BIGINT) FROM (SELECT CAST(SUBSTRING(CONCAT(");
            text(sql)?;
            sql.push(", 'x') FROM ")
                .push_bind(INTEGER)
                .push(") AS NUMERIC(20,0)) AS n) AS integer_token)");
        } else {
            sql.push("CASE WHEN CONCAT(");
            text(sql)?;
            sql.push(", 'x') REGEXP ").push_bind(INTEGER);
            sql.push(" THEN CASE WHEN CAST(");
            text(sql)?;
            sql.push(" AS DECIMAL(20,0)) BETWEEN -9223372036854775808 AND 9223372036854775807 THEN CAST(");
            text(sql)?;
            sql.push(" AS SIGNED) END END");
        }
        Ok(())
    }
}

// The failing branch must depend on the current row on servers that
// pre-evaluate constant arithmetic during planning. Keys are nonempty.
pub(super) fn overflow(sql: &mut Sql, dialect: Dialect, level: usize) {
    match dialect {
        Dialect::Sqlite => sql.push("abs(-9223372036854775808)"),
        Dialect::Postgres => sql.push(format!("9223372036854775807::bigint + length(CAST(q{level}.id AS TEXT))::bigint")),
        Dialect::MySql => sql.push(format!("CAST(9223372036854775807 AS SIGNED) + CAST(length(CAST(q{level}.id AS CHAR)) AS SIGNED)")),
    };
}
