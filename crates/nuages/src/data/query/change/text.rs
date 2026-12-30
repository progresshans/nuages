//! Character positions use Unicode scalar values. A SQL NULL input stays
//! NULL, including on engines whose native CONCAT would skip it.
use super::*;

pub(in crate::data::query) struct Call {
    input: Node,
    operation: Operation,
}

enum Operation {
    Lower,
    Upper,
    Trim,
    LTrim,
    RTrim,
    Suffix(usize),
    Concat(Node),
    Length,
    ByteLength,
    Position(Node),
    Replace(Node, Node),
    Substr(u32, u32),
}

impl<M, S: AsRef<str> + ?Sized> From<&S> for ValueExpr<M, String> {
    fn from(value: &S) -> Self {
        Self::literal(value.into_literal())
    }
}

impl<M, S: AsRef<str> + ?Sized> From<&S> for ValueExpr<M, Option<String>> {
    fn from(value: &S) -> Self {
        Self::literal(value.into_literal())
    }
}

fn call<M, T: Store>(input: Node, operation: Operation) -> ValueExpr<M, T> {
    ValueExpr::new(Node::TextCall(Arc::new(Call { input, operation })))
}

macro_rules! text_methods {
    ($text:ty, $count:ty) => {
        impl<M: Model> Column<M, $text> {
            /// Fold ASCII A-Z to a-z. Other characters are unchanged.
            pub fn lower(self) -> ValueExpr<M, $text> {
                self.expr().lower()
            }
            /// Fold ASCII a-z to A-Z. Other characters are unchanged.
            pub fn upper(self) -> ValueExpr<M, $text> {
                self.expr().upper()
            }
            /// Remove ordinary spaces (U+0020) from both ends.
            pub fn trim(self) -> ValueExpr<M, $text> {
                self.expr().trim()
            }
            pub fn ltrim(self) -> ValueExpr<M, $text> {
                self.expr().ltrim()
            }
            pub fn rtrim(self) -> ValueExpr<M, $text> {
                self.expr().rtrim()
            }
            /// Case-sensitive literal prefix. Percent and underscore are ordinary characters.
            pub fn starts_with(self, prefix: &str) -> Filter<M> {
                self.expr().starts_with(prefix)
            }
            /// Case-sensitive literal suffix. Percent and underscore are ordinary characters.
            pub fn ends_with(self, suffix: &str) -> Filter<M> {
                self.expr().ends_with(suffix)
            }
            pub fn concat(self, suffix: impl Into<ValueExpr<M, String>>) -> ValueExpr<M, $text> {
                self.expr().concat(suffix)
            }
            pub fn length(self) -> ValueExpr<M, $count> {
                self.expr().length()
            }
            pub fn byte_length(self) -> ValueExpr<M, $count> {
                self.expr().byte_length()
            }
            pub fn position(self, needle: impl Into<ValueExpr<M, String>>) -> ValueExpr<M, $count> {
                self.expr().position(needle)
            }
            pub fn replace(
                self,
                needle: impl Into<ValueExpr<M, String>>,
                replacement: impl Into<ValueExpr<M, String>>,
            ) -> ValueExpr<M, $text> {
                self.expr().replace(needle, replacement)
            }
            pub fn substr(self, start: u32, count: u32) -> ValueExpr<M, $text> {
                self.expr().substr(start, count)
            }
        }

        impl<M: Model> ValueExpr<M, $text> {
            pub fn contains(self, needle: &str) -> Filter<M> {
                self.position(needle).gt(0)
            }

            pub fn starts_with(self, prefix: &str) -> Filter<M> {
                self.position(prefix).eq(1)
            }

            pub fn ends_with(self, suffix: &str) -> Filter<M> {
                let end: Self = call(self.node, Operation::Suffix(suffix.chars().count()));
                end.eq(suffix)
            }
        }

        impl<M> ValueExpr<M, $text> {
            /// Fold ASCII A-Z to a-z. Other characters are unchanged.
            pub fn lower(self) -> Self {
                call(self.node, Operation::Lower)
            }

            /// Fold ASCII a-z to A-Z. Other characters are unchanged.
            pub fn upper(self) -> Self {
                call(self.node, Operation::Upper)
            }

            /// Remove ordinary spaces (U+0020) from both ends.
            pub fn trim(self) -> Self {
                call(self.node, Operation::Trim)
            }

            /// Remove leading ordinary spaces (U+0020).
            pub fn ltrim(self) -> Self {
                call(self.node, Operation::LTrim)
            }

            /// Remove trailing ordinary spaces (U+0020).
            pub fn rtrim(self) -> Self {
                call(self.node, Operation::RTrim)
            }

            /// Append a required string, column or expression.
            pub fn concat(self, suffix: impl Into<ValueExpr<M, String>>) -> Self {
                call(self.node, Operation::Concat(suffix.into().node))
            }

            /// Number of Unicode scalar values, including trailing spaces.
            pub fn length(self) -> ValueExpr<M, $count> {
                call(self.node, Operation::Length)
            }

            /// Number of bytes in the database's UTF-8 representation.
            pub fn byte_length(self) -> ValueExpr<M, $count> {
                call(self.node, Operation::ByteLength)
            }

            /// One-based first literal match, or zero if there is no match.
            pub fn position(self, needle: impl Into<ValueExpr<M, String>>) -> ValueExpr<M, $count> {
                call(self.node, Operation::Position(needle.into().node))
            }

            /// Replace all non-overlapping literal matches. An empty needle leaves the input intact.
            pub fn replace(
                self,
                needle: impl Into<ValueExpr<M, String>>,
                replacement: impl Into<ValueExpr<M, String>>,
            ) -> Self {
                call(
                    self.node,
                    Operation::Replace(needle.into().node, replacement.into().node),
                )
            }

            /// Take up to `count` characters starting at the one-based `start`.
            /// Zero is an invalid start. A zero count returns the empty string.
            pub fn substr(self, start: u32, count: u32) -> Self {
                call(self.node, Operation::Substr(start, count))
            }
        }
    };
}
text_methods!(String, i64);
text_methods!(Option<String>, Option<i64>);

impl Call {
    pub(super) fn visit_local(
        &self,
        visit: &mut dyn FnMut(&'static Field) -> Result<()>,
    ) -> Result<()> {
        self.input.visit_local(visit)?;
        match &self.operation {
            Operation::Concat(value) | Operation::Position(value) => value.visit_local(visit),
            Operation::Replace(from, to) => {
                from.visit_local(visit)?;
                to.visit_local(visit)
            }
            Operation::Lower
            | Operation::Upper
            | Operation::Trim
            | Operation::LTrim
            | Operation::RTrim
            | Operation::Suffix(_)
            | Operation::Length
            | Operation::ByteLength
            | Operation::Substr(..) => Ok(()),
        }
    }

    pub(super) fn render(&self, sql: &mut Sql, dialect: Dialect, level: usize) -> Result<()> {
        let text = |sql: &mut Sql, arg: &Node| arg.render(sql, dialect, level, Kind::Text);
        let mysql = dialect == Dialect::MySql;
        let pg = dialect == Dialect::Postgres;
        let count = matches!(
            self.operation,
            Operation::Length | Operation::ByteLength | Operation::Position(_)
        );
        if count && (pg || mysql) {
            sql.push("CAST(");
        }
        match &self.operation {
            Operation::Lower | Operation::Upper => {
                let upper = matches!(self.operation, Operation::Upper);
                if mysql {
                    super::super::comparison::mysql_ascii_case(sql, upper, [true; 26], |sql| {
                        text(sql, &self.input)
                    })?;
                } else {
                    sql.push(if upper { "UPPER(" } else { "LOWER(" });
                    text(sql, &self.input)?;
                    sql.push(if pg { " COLLATE \"C\")" } else { ")" });
                }
            }
            Operation::Trim | Operation::LTrim | Operation::RTrim => {
                sql.push(match self.operation {
                    Operation::LTrim => "LTRIM(",
                    Operation::RTrim => "RTRIM(",
                    _ => "TRIM(",
                });
                text(sql, &self.input)?;
                sql.push(")");
            }
            Operation::Suffix(len) => {
                // SQLite SUBSTR(x, -0) is the entire string. Take zero
                // characters explicitly, preserving a NULL input.
                let length = i64::try_from(*len).map_err(|_| Error::Invalid("suffix length"))?;
                if pg {
                    i32::try_from(length)
                        .map_err(|_| Error::Invalid("PostgreSQL suffix length"))?;
                }
                sql.push(if pg || mysql { "RIGHT(" } else { "SUBSTR(" });
                text(sql, &self.input)?;
                match dialect {
                    Dialect::Postgres => {
                        sql.push(", CAST(").push_bind(length).push(" AS INTEGER))")
                    }
                    Dialect::MySql => sql.push(", ").push_bind(length).push(")"),
                    Dialect::Sqlite if length == 0 => sql.push(", 1, 0)"),
                    Dialect::Sqlite => sql.push(", ").push_bind(-length).push(")"),
                };
            }
            Operation::Concat(suffix) => {
                sql.push(if mysql { "CONCAT(" } else { "(" });
                text(sql, &self.input)?;
                sql.push(if mysql { ", " } else { " || " });
                text(sql, suffix)?;
                sql.push(")");
            }
            Operation::Length | Operation::ByteLength => {
                let bytes = matches!(self.operation, Operation::ByteLength);
                sql.push(match (bytes, dialect) {
                    (true, Dialect::Sqlite) => "LENGTH(CAST(",
                    (true, _) => "OCTET_LENGTH(",
                    (false, Dialect::Sqlite) => "LENGTH(",
                    (false, _) => "CHAR_LENGTH(",
                });
                text(sql, &self.input)?;
                sql.push(if bytes && dialect == Dialect::Sqlite {
                    " AS BLOB))"
                } else {
                    ")"
                });
            }
            Operation::Position(needle) => {
                sql.push(if pg { "STRPOS(" } else { "INSTR(" });
                text(sql, &self.input)?;
                sql.push(", ");
                text(sql, needle)?;
                sql.push(")");
            }
            Operation::Replace(from, to) => {
                sql.push("REPLACE(");
                text(sql, &self.input)?;
                sql.push(", ");
                text(sql, from)?;
                sql.push(", ");
                text(sql, to)?;
                sql.push(")");
            }
            Operation::Substr(start, count) => {
                if *start == 0 {
                    return Err(Error::Invalid("substring starts at one"));
                }
                sql.push("SUBSTR(");
                text(sql, &self.input)?;
                for &n in [start, count] {
                    sql.push(", ");
                    if pg {
                        // PostgreSQL SUBSTR takes int4, while binds are int8.
                        i32::try_from(n)
                            .map_err(|_| Error::Invalid("PostgreSQL substring position"))?;
                        sql.push("CAST(")
                            .push_bind(i64::from(n))
                            .push(" AS INTEGER)");
                    } else {
                        sql.push_bind(i64::from(n));
                    }
                }
                sql.push(")");
            }
        }
        if count && (pg || mysql) {
            sql.push(if pg { " AS BIGINT)" } else { " AS SIGNED)" });
        }
        Ok(())
    }
}
