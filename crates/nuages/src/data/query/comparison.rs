//! Typed boundaries and portable text matching. A search bound is not an
//! assignment: it can lie outside an integer field's permitted storage range.
use super::{Column, Error, Expr, Filter, Key, Kind, Result, Scalar, Sql, Store, UuidKey};
use crate::{Date, Decimal, LocalTime, UtcDateTime, db::Dialect};

/// A literal accepted by a typed comparison. A borrowed string is copied
/// into the query, and a required value can match an optional column.
/// The result still passes through the declared type's storage codec.
///
/// ```compile_fail
/// use nuages::data::Column;
/// fn wrong_type<M>(quantity: Column<M, Option<i64>>) {
///     quantity.eq("5");
/// }
/// ```
///
/// ```compile_fail
/// use nuages::data::Column;
/// fn required<M>(name: Column<M, String>) {
///     name.eq(None);
/// }
/// ```
pub trait QueryLiteral<T: Store> {
    fn into_literal(self) -> T;
}

impl<T: Store> QueryLiteral<T> for T {
    fn into_literal(self) -> T {
        self
    }
}

impl<T: Store> QueryLiteral<Option<T>> for T {
    fn into_literal(self) -> Option<T> {
        Some(self)
    }
}

impl<S: AsRef<str> + ?Sized> QueryLiteral<String> for &S {
    fn into_literal(self) -> String {
        self.as_ref().to_owned()
    }
}

impl<S: AsRef<str> + ?Sized> QueryLiteral<Option<String>> for &S {
    fn into_literal(self) -> Option<String> {
        Some(self.into_literal())
    }
}

/// Ordered comparisons on a nullable field take its non-null value type.
/// NULL is tested using `is_null`/`is_not_null` and follows SQL three-valued logic.
pub trait Ordered: Store {
    type Bound: Store;
}
macro_rules! ordered {
    ($($t:ty),*)=>{$(impl Ordered for $t {type Bound=Self;})*}
}
ordered!(
    i16,
    i32,
    u16,
    u32,
    i64,
    String,
    Date,
    LocalTime,
    UtcDateTime
);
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
#[derive(PartialEq, Eq)]
pub(super) enum Operand {
    Value(Scalar),
    Column(&'static super::Field),
}
impl<M, T: Ordered> Column<M, T> {
    fn compare(self, op: Compare, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        Filter::new(Expr::Compare(
            self.0,
            op,
            Operand::Value(value.into_literal().scalar()),
        ))
    }
    pub fn lt(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.compare(Compare::Lt, value)
    }
    pub fn lte(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.compare(Compare::Lte, value)
    }
    pub fn gt(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.compare(Compare::Gt, value)
    }
    pub fn gte(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.compare(Compare::Gte, value)
    }
    /// Inclusive at both ends. Reversed bounds match no rows.
    pub fn between(
        self,
        lower: impl QueryLiteral<T::Bound>,
        upper: impl QueryLiteral<T::Bound>,
    ) -> Filter<M> {
        self.gte(lower).and(self.lte(upper))
    }
    pub fn compare_column(self, op: Compare, other: Self) -> Filter<M> {
        Filter::new(Expr::Compare(self.0, op, Operand::Column(other.0)))
    }
}
impl<M, T: Store> Column<M, T> {
    pub fn ne(self, value: impl QueryLiteral<T>) -> Filter<M> {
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
            mysql_ascii_case(sql, false, present, |sql| {
                sql.push("CAST(").push(column).push(" AS BINARY)");
                Ok(())
            })?;
            sql.push(",");
        }
    }
    sql.push_bind(needle).push(") > 0");
    Ok(())
}

// MySQL's native case conversion also folds non-ASCII characters.
// REPLACE matches literally. For icontains, only the ASCII letters
// present in the needle need to change case.
pub(super) fn mysql_ascii_case(
    sql: &mut Sql,
    upper: bool,
    letters: [bool; 26],
    input: impl FnOnce(&mut Sql) -> Result<()>,
) -> Result<()> {
    for _ in letters.iter().filter(|&&present| present) {
        sql.push("REPLACE(");
    }
    input(sql)?;
    for (lower, present) in ('a'..='z').zip(letters) {
        if present {
            let capital = lower.to_ascii_uppercase();
            let (from, to) = if upper {
                (lower, capital)
            } else {
                (capital, lower)
            };
            sql.push(format!(", '{from}', '{to}')"));
        }
    }
    Ok(())
}
