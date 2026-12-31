//! Typed, model-local values shared by SELECT, predicates and UPDATE.
use super::*;
use std::ops::{Add, Mul, Sub};

mod calendar;
mod comparison;
mod function;
pub use function::SqlFunction;
mod number;
mod render;
mod text;
pub(super) use comparison::Comparison;
mod json_path;
pub use json_path::JsonLookup;

#[derive(Clone, Copy)]
pub(super) enum Division {
    Quotient,
    Remainder,
}

#[derive(Clone)]
pub(super) enum Node {
    Literal(Scalar),
    Column(&'static Field),
    InvalidColumn,
    TextCall(Arc<text::Call>),
    Function(Arc<function::Call>),
    Math(Arc<Node>, &'static str, Arc<Node>),
    Divide(Arc<Node>, Division, Arc<Node>),
    Number(Arc<Node>, Kind, number::Op),
    Choose(Arc<Expr>, Arc<Node>, Arc<Node>),
    Coalesce(Arc<Node>, Arc<Node>),
    NullIf(Arc<Node>, Arc<Node>),
    Boolean(Arc<Expr>),
    JsonPath(Arc<json_path::Lookup>, json_path::Read),
    Text(Arc<Node>),
    TryInteger(Arc<Node>),
    Calendar(Arc<Node>, Kind, calendar::Part),
}

/// A database-side value for one model and one Rust type. Clone it to
/// reuse its expression in several projections, conditions or assignments.
pub struct ValueExpr<M, T> {
    pub(super) node: Node,
    pub(super) alias: Option<&'static str>,
    marker: Marker<(M, T)>,
}

impl<M, T> Clone for ValueExpr<M, T> {
    fn clone(&self) -> Self {
        Self {
            node: self.node.clone(),
            alias: self.alias,
            marker: PhantomData,
        }
    }
}

impl<M, T: Store> ValueExpr<M, T> {
    fn new(node: Node) -> Self {
        Self {
            node,
            alias: None,
            marker: PhantomData,
        }
    }

    pub fn literal(value: T) -> Self {
        Self::new(Node::Literal(value.scalar()))
    }

    /// SQL CASE WHEN. An unknown predicate takes the else branch.
    pub fn when(condition: Filter<M>, yes: Self, no: Self) -> Self {
        Self::new(Node::Choose(condition.0, yes.node.into(), no.node.into()))
    }

    /// Give this result a name for selection and ordering. Names are
    /// validated together when the projection is compiled.
    #[must_use]
    pub fn named(mut self, name: &'static str) -> Self {
        self.alias = Some(name);
        self
    }

    fn math(self, op: &'static str, other: Self) -> Self {
        Self::new(Node::Math(self.node.into(), op, other.node.into()))
    }
}

impl<M: Model, T: Store> ValueExpr<M, T> {
    pub(super) fn render(&self, sql: &mut Sql, dialect: Dialect, level: usize) -> Result<()> {
        self.node.render_read::<M>(sql, dialect, level, T::KIND)
    }
}

impl<M, T: Store> From<T> for ValueExpr<M, T> {
    fn from(value: T) -> Self {
        Self::literal(value)
    }
}

impl<M: Model, T: Store + 'static> From<Column<M, T>> for ValueExpr<M, T> {
    fn from(column: Column<M, T>) -> Self {
        column.expr()
    }
}

impl<M: Model, T: Store + 'static> Column<M, T> {
    pub fn expr(self) -> ValueExpr<M, T> {
        let node = match relations::typed(self) {
            Ok(field) => Node::Column(field),
            Err(_) => Node::InvalidColumn,
        };
        ValueExpr::new(node)
    }
    pub fn set_expr(self, expr: ValueExpr<M, T>) -> Assignment<M> {
        let node = if relations::typed(self).is_ok() {
            expr.node
        } else {
            Node::InvalidColumn
        };
        Assignment(self.0, node, PhantomData)
    }
}

impl<M, T: Store> ValueExpr<M, Option<T>> {
    /// Supply a non-null default, so the output no longer needs Option.
    pub fn coalesce(self, fallback: impl Into<ValueExpr<M, T>>) -> ValueExpr<M, T> {
        ValueExpr::new(Node::Coalesce(
            self.node.into(),
            fallback.into().node.into(),
        ))
    }

    /// Try another nullable expression before choosing a final default.
    pub fn or_else(self, fallback: impl Into<Self>) -> Self {
        Self::new(Node::Coalesce(
            self.node.into(),
            fallback.into().node.into(),
        ))
    }
}

impl<M, T: Ordered> ValueExpr<M, T> {
    /// Keep the original value unless it equals the supplied non-null value.
    /// A nullable input remains a single Option.
    pub fn null_if(
        self,
        other: impl Into<ValueExpr<M, T::Bound>>,
    ) -> ValueExpr<M, Option<T::Bound>> {
        ValueExpr::new(Node::NullIf(self.node.into(), other.into().node.into()))
    }
}

// A required operand can be passed to a nullable function argument
// without changing its SQL representation. The reverse needs coalesce().
impl<M, T: Store> From<T> for ValueExpr<M, Option<T>> {
    fn from(value: T) -> Self {
        Self::literal(Some(value))
    }
}
impl<M, T: Store> From<ValueExpr<M, T>> for ValueExpr<M, Option<T>> {
    fn from(value: ValueExpr<M, T>) -> Self {
        Self::new(value.node)
    }
}
impl<M: Model, T: Store + 'static> From<Column<M, T>> for ValueExpr<M, Option<T>> {
    fn from(column: Column<M, T>) -> Self {
        column.expr().into()
    }
}

macro_rules! integer {
    ($number:ty, $text:ty) => {
        impl<M> ValueExpr<M, $number> {
            pub fn as_text(self) -> ValueExpr<M, $text> {
                ValueExpr::new(Node::Text(self.node.into()))
            }

            /// Divide signed integers, truncating towards zero. A NULL
            /// operand or a zero divisor returns None. MIN / -1 overflows.
            pub fn quotient(
                self,
                divisor: impl Into<ValueExpr<M, Option<i64>>>,
            ) -> ValueExpr<M, Option<i64>> {
                ValueExpr::new(Node::Divide(
                    self.node.into(),
                    Division::Quotient,
                    divisor.into().node.into(),
                ))
            }

            /// The signed remainder of the same checked division. A nonzero
            /// remainder has the dividend's sign. MIN % -1 is an overflow.
            pub fn remainder(
                self,
                divisor: impl Into<ValueExpr<M, Option<i64>>>,
            ) -> ValueExpr<M, Option<i64>> {
                ValueExpr::new(Node::Divide(
                    self.node.into(),
                    Division::Remainder,
                    divisor.into().node.into(),
                ))
            }
        }
    };
}
integer!(i64, String);
integer!(Option<i64>, Option<String>);

macro_rules! text_integer {
    ($ty:ty) => {
        impl<M> ValueExpr<M, $ty> {
            /// Parse canonical signed decimal text. Missing, malformed and
            /// out-of-range values become NULL rather than zero or a clamp.
            pub fn try_integer(self) -> ValueExpr<M, Option<i64>> {
                ValueExpr::new(Node::TryInteger(self.node.into()))
            }
        }
    };
}
text_integer!(String);
text_integer!(Option<String>);

macro_rules! integer_op {
    ($trait:ident,$method:ident,$operator:literal,$($int:ty),+) => { $(
        impl<M> $trait for ValueExpr<M, $int> {
            type Output = Self;
            fn $method(self, other: Self) -> Self {
                self.math($operator, other)
            }
        }
        impl<M> $trait<ValueExpr<M, Option<$int>>> for ValueExpr<M, $int> {
            type Output = ValueExpr<M, Option<$int>>;
            fn $method(self, other: Self::Output) -> Self::Output {
                Self::Output::from(self).math($operator, other)
            }
        }
        impl<M, R: Into<ValueExpr<M, Option<$int>>>> $trait<R> for ValueExpr<M, Option<$int>> {
            type Output = Self;
            fn $method(self, other: R) -> Self {
                self.math($operator, other.into())
            }
        }
        impl<M> $trait<$int> for ValueExpr<M, $int> {
            type Output = Self;
            fn $method(self, other: $int) -> Self {
                self.math($operator, Self::literal(other))
            }
        }
    )+ };
}
integer_op!(Add, add, "+", i64, i32, i16, u32, u16);
integer_op!(Sub, sub, "-", i64, i32, i16, u32, u16);
integer_op!(Mul, mul, "*", i64, i32, i16, u32, u16);

// Monetary multiplication requires an explicit rounding decision. Addition
// and subtraction of numbers with equal scale use the stored units directly.
macro_rules! decimal_op {
    ($trait:ident,$method:ident,$operator:literal) => {
        impl<M, const P: u8, const S: u8> $trait for ValueExpr<M, crate::Decimal<P, S>> {
            type Output = Self;
            fn $method(self, other: Self) -> Self {
                self.math($operator, other)
            }
        }
        impl<M, const P: u8, const S: u8> $trait<crate::Decimal<P, S>>
            for ValueExpr<M, crate::Decimal<P, S>>
        {
            type Output = Self;
            fn $method(self, other: crate::Decimal<P, S>) -> Self {
                self.math($operator, Self::literal(other))
            }
        }
    };
}
decimal_op!(Add, add, "+");
decimal_op!(Sub, sub, "-");

// A database extension can violate its declared nullability. Reject the
// unexpected NULL before a permissive decoder can turn it into zero or "".
pub(super) fn read_result<T: Store>(row: &Row, alias: &str) -> Result<T> {
    if !T::NULLABLE && row.0.is_null(alias)? {
        return Err(Error::Storage);
    }
    T::read(row, alias)
}

pub(super) fn readable<M: Model>(field: &'static Field) -> Result<()> {
    registered::<M>(field)?;
    if !M::COLUMNS.contains(&field.column) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

impl Node {
    // Both a scalar projection and an aggregate input must authorize
    // every operand, even in an unselected branch of a CASE.
    pub(super) fn render_read<M: Model>(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
        kind: Kind,
    ) -> Result<()> {
        self.visit_local(&mut readable::<M>)?;
        self.render(sql, dialect, level, kind)
    }

    pub(super) fn literal(&self) -> Result<&Scalar> {
        if let Self::Literal(v) = self {
            Ok(v)
        } else {
            Err(Error::Invalid("row expression on insert"))
        }
    }

    pub(super) fn visit_local(
        &self,
        field: &mut dyn FnMut(&'static Field) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Literal(_) => Ok(()),
            Self::InvalidColumn => Err(Error::Invalid("expression column")),
            Self::Column(source) => field(source),
            Self::TextCall(call) => call.visit_local(field),
            Self::Function(call) => call.visit_local(field),
            Self::Math(a, _, b)
            | Self::Divide(a, _, b)
            | Self::Coalesce(a, b)
            | Self::NullIf(a, b) => {
                a.visit_local(field)?;
                b.visit_local(field)
            }
            Self::Number(input, ..) => input.visit_local(field),
            Self::Choose(test, a, b) => {
                test.visit_local(field)?;
                a.visit_local(field)?;
                b.visit_local(field)
            }
            Self::Boolean(test) => test.visit_local(field),
            Self::JsonPath(path, _) => path.input.visit_local(field),
            Self::Text(expr) | Self::TryInteger(expr) => expr.visit_local(field),
            Self::Calendar(expr, ..) => expr.visit_local(field),
        }
    }

    // MySQL evaluates single-table assignments left to right. Reading a
    // sibling target would silently give a different result on other engines.
    pub(super) fn check<M: Model>(&self, field: &Field, written: &BTreeSet<&str>) -> Result<()> {
        self.visit_local(&mut |source| {
            registered::<M>(source)?;
            if source.name != field.name && written.contains(source.name) {
                return Err(Error::Invalid("expression reads another updated column"));
            }
            Ok(())
        })
    }
}

pub(super) fn store(sql: &mut Sql, dialect: Dialect, field: &Field, node: &Node) -> Result<()> {
    if let Node::Literal(value) = node {
        return bind(sql, dialect, field, value);
    }
    if matches!(field.kind, Kind::Pg(_)) {
        return Err(Error::Invalid(
            "PostgreSQL collection assignments require typed values",
        ));
    }
    if field.native && field.kind == Kind::Document && dialect != Dialect::Sqlite {
        // Expressions can introduce a lossless text document that the
        // server's binary JSON format cannot represent. Validate the final
        // literal after an application edit, before issuing any write.
        return Err(Error::Invalid(
            "native document assignments require a value or JSON patch",
        ));
    }
    crate::data::native::store(sql, dialect, field.kind, field.native, |sql| {
        node.render(sql, dialect, 0, field.kind)
    })
}

pub(super) fn assignments<M: Model>(
    sql: &mut Sql,
    dialect: Dialect,
    values: &[Assignment<M>],
) -> Result<bool> {
    validate(values, false)?;
    for (i, Assignment(field, node, _)) in values.iter().enumerate() {
        if i > 0 {
            sql.push(", ");
        }
        sql.push(ident(field.column)).push(" = ");
        store(sql, dialect, field, node)?;
    }
    clock::WriteTime::modification::<M>()?.update::<M>(sql, dialect, !values.is_empty())
}

impl<M: Model> QuerySet<M> {
    pub(in crate::data) async fn update_where_on(
        &self,
        conn: &mut Conn,
        values: Vec<Assignment<M>>,
    ) -> Result<u64> {
        if M::FIELDS.iter().any(|f| f.kind == Kind::Revision) {
            return Err(Error::Invalid(
                "use a keyed update with the expected revision",
            ));
        }
        let mut sql = db::query("UPDATE ");
        sql.push(ident(M::TABLE)).push(" AS q0 SET ");
        assignments(&mut sql, conn.dialect(), &values)?;
        self.write_predicates(&mut sql, conn.dialect())?;
        Ok(sql.execute(conn).await?.rows_affected())
    }
}
