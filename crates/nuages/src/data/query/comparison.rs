//! Typed boundaries and portable text matching. A search bound is not an
//! assignment: it can lie outside an integer field's permitted storage range.
use super::{Column, Error, Expr, Filter, Key, Kind, Result, Scalar, Sql, Store, UuidKey};
use crate::{Date, Decimal, LocalTime, UtcDateTime, db::Dialect};

/// Ordered comparisons on a nullable field take its non-null value type.
/// NULL is tested using `is_null`/`is_not_null` and follows SQL three-valued logic.
pub trait Ordered: Store {
    type Bound: Store;
}
macro_rules! ordered {
    ($($t:ty),*)=>{$(impl Ordered for $t {type Bound=Self;})*}
}
ordered!(i64, String, Date, LocalTime, UtcDateTime);
impl<const P: u8, const S: u8> Ordered for Decimal<P, S> {
    type Bound = Self;
}
impl<M> Ordered for Key<M> {
    type Bound = Self;
}
impl<M> Ordered for UuidKey<M> {
    type Bound = Self;
}
impl<T: Ordered> Ordered for Option<T> {
    type Bound = T::Bound;
}

/// Comparison between two columns of the same model and type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Eq,
    Ne,
    Lt,
    Lte,
    Gt,
    Gte,
}

impl Compare {
    pub(super) fn sql(self) -> &'static str {
        match self {
            Self::Eq => " = ",
            Self::Ne => " <> ",
            Self::Lt => " < ",
            Self::Lte => " <= ",
            Self::Gt => " > ",
            Self::Gte => " >= ",
        }
    }
}
pub(super) enum Operand {
    Value(Scalar),
    Column(&'static super::Field),
}
impl<M, T: Ordered> Column<M, T> {
    fn compare(self, op: Compare, value: T::Bound) -> Filter<M> {
        Filter::new(Expr::Compare(self.0, op, Operand::Value(value.scalar())))
    }
    pub fn lt(self, value: T::Bound) -> Filter<M> {
        self.compare(Compare::Lt, value)
    }
    pub fn lte(self, value: T::Bound) -> Filter<M> {
        self.compare(Compare::Lte, value)
    }
    pub fn gt(self, value: T::Bound) -> Filter<M> {
        self.compare(Compare::Gt, value)
    }
    pub fn gte(self, value: T::Bound) -> Filter<M> {
        self.compare(Compare::Gte, value)
    }
    /// Inclusive at both ends. Reversed bounds match no rows.
    pub fn between(self, lower: T::Bound, upper: T::Bound) -> Filter<M> {
        self.gte(lower).and(self.lte(upper))
    }
    pub fn compare_column(self, op: Compare, other: Self) -> Filter<M> {
        Filter::new(Expr::Compare(self.0, op, Operand::Column(other.0)))
    }
}
impl<M, T: Store> Column<M, T> {
    pub fn ne(self, value: T) -> Filter<M> {
        !self.eq(value)
    }
}
impl<M, T> Column<M, Option<T>> {
    pub fn is_not_null(self) -> Filter<M> {
        !self.is_null()
    }
}

impl<M> Column<M, Option<String>> {
    pub fn contains(self, value: &str) -> Filter<M> {
        Filter::new(Expr::Contains(self.0, value.to_owned()))
    }
}
macro_rules! text_search {
    ($t:ty) => {
        impl<M> Column<M, $t> {
            /// Literal substring search folding ASCII A-Z only. Non-ASCII
            /// characters, accents and metacharacters remain literal.
            pub fn icontains(self, needle: &str) -> Filter<M> {
                Filter::new(Expr::IContains(self.0, needle.to_ascii_lowercase()))
            }
        }
    };
}
text_search!(String);
text_search!(Option<String>);

pub(super) fn insensitive(
    sql: &mut Sql,
    dialect: Dialect,
    field: &super::Field,
    column: &str,
    needle: &str,
) -> Result<()> {
    if field.kind != Kind::Text || needle.contains('\0') {
        return Err(Error::Invalid(field.name));
    }
    match dialect {
        Dialect::Sqlite => {
            sql.push("instr(lower(").push(column).push("),");
        }
        Dialect::Postgres => {
            sql.push("strpos(lower(")
                .push(column)
                .push(" COLLATE \"C\"),");
        }
        Dialect::MySql => {
            // MySQL LOWER on utf8mb4 also folds non-ASCII. Substitute only
            // the ASCII letters in the needle on the binary column.
            let mut present = [false; 26];
            for b in needle.bytes().filter(u8::is_ascii_lowercase) {
                present[usize::from(b - b'a')] = true;
            }
            sql.push("instr(");
            for _ in present.iter().filter(|b| **b) {
                sql.push("REPLACE(");
            }
            sql.push("CAST(").push(column).push(" AS BINARY)");
            for (b, yes) in (b'a'..=b'z').zip(present) {
                if yes {
                    sql.push(format!(
                        ", '{}','{}')",
                        char::from(b.to_ascii_uppercase()),
                        char::from(b)
                    ));
                }
            }
            sql.push(",");
        }
    }
    sql.push_bind(needle).push(") > 0");
    Ok(())
}
