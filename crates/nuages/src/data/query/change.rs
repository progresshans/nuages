//! Row expressions for UPDATE. A condition belongs to the row being
//! written, and the outer query still carries scope and version checks.
use super::*;
use std::ops::{Add, Mul, Sub};

pub(super) enum Node {
    Literal(Scalar),
    Column(&'static Field),
    Math(Box<Node>, &'static str, Box<Node>),
    Choose(Arc<Expr>, Box<Node>, Box<Node>),
}

/// A database-side value for one model and one field type. Build it from
/// a column with `.expr()`, a constant or a conditional on the current row.
pub struct ValueExpr<M, T>(Node, Marker<(M, T)>);

impl<M, T: Store> ValueExpr<M, T> {
    pub fn literal(value: T) -> Self {
        Self(Node::Literal(value.scalar()), PhantomData)
    }
    pub fn when(condition: Filter<M>, yes: Self, no: Self) -> Self {
        Self(
            Node::Choose(condition.0, Box::new(yes.0), Box::new(no.0)),
            PhantomData,
        )
    }
    fn math(self, op: &'static str, other: Self) -> Self {
        Self(
            Node::Math(Box::new(self.0), op, Box::new(other.0)),
            PhantomData,
        )
    }
}
impl<M, T: Store> Column<M, T> {
    pub fn expr(self) -> ValueExpr<M, T> {
        ValueExpr(Node::Column(self.0), PhantomData)
    }
    pub fn set_expr(self, expr: ValueExpr<M, T>) -> Assignment<M> {
        Assignment(self.0, expr.0, PhantomData)
    }
}

macro_rules! integer_op {
    ($trait:ident,$method:ident,$operator:literal) => {
        impl<M> $trait for ValueExpr<M, i64> {
            type Output = Self;
            fn $method(self, other: Self) -> Self {
                self.math($operator, other)
            }
        }
        impl<M> $trait<i64> for ValueExpr<M, i64> {
            type Output = Self;
            fn $method(self, other: i64) -> Self {
                self.math($operator, Self::literal(other))
            }
        }
    };
}
integer_op!(Add, add, "+");
integer_op!(Sub, sub, "-");
integer_op!(Mul, mul, "*");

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

impl Node {
    pub(super) fn literal(&self) -> Result<&Scalar> {
        if let Self::Literal(v) = self {
            Ok(v)
        } else {
            Err(Error::Invalid("row expression on insert"))
        }
    }

    // MySQL evaluates single-table assignments left to right. Reading a
    // sibling target would silently give a different result on other engines.
    pub(super) fn check<M: Model>(&self, field: &Field, written: &BTreeSet<&str>) -> Result<()> {
        let input = |source: &Field| -> Result<()> {
            registered::<M>(source)?;
            if source.name != field.name && written.contains(source.name) {
                return Err(Error::Invalid("expression reads another updated column"));
            }
            Ok(())
        };
        match self {
            Self::Literal(_) => Ok(()),
            Self::Column(c) => {
                input(c)?;
                if (c.kind, c.nullable, c.target) != (field.kind, field.nullable, field.target) {
                    return Err(Error::Invalid("incompatible source column"));
                }
                Ok(())
            }
            Self::Math(a, _, b) => {
                if !matches!(field.kind, Kind::Integer | Kind::Decimal { .. }) || field.nullable {
                    return Err(Error::Invalid("numeric column required"));
                }
                a.check::<M>(field, written)?;
                b.check::<M>(field, written)
            }
            Self::Choose(test, a, b) => {
                condition(test, &input)?;
                a.check::<M>(field, written)?;
                b.check::<M>(field, written)
            }
        }
    }

    fn render(&self, field: &Field, sql: &mut Sql, dialect: Dialect) -> Result<()> {
        match self {
            Self::Literal(value) => bind(sql, field, value)?,
            Self::Column(source) => {
                sql.push("q0.").push(ident(source.column));
            }
            Self::Math(a, op, b) => {
                sql.push("(");
                a.render(field, sql, dialect)?;
                sql.push(*op);
                b.render(field, sql, dialect)?;
                sql.push(")");
            }
            Self::Choose(test, yes, no) => {
                sql.push("CASE WHEN ");
                predicate(sql, dialect, None, test, 0, None)?;
                sql.push(" THEN ");
                yes.render(field, sql, dialect)?;
                sql.push(" ELSE ");
                no.render(field, sql, dialect)?;
                sql.push(" END");
            }
        }
        Ok(())
    }

    fn arithmetic(&self) -> bool {
        match self {
            Self::Math(..) => true,
            Self::Choose(_, a, b) => a.arithmetic() || b.arithmetic(),
            _ => false,
        }
    }
}

fn condition(expr: &Expr, field: &impl Fn(&Field) -> Result<()>) -> Result<()> {
    match expr {
        Expr::Constant(_) => Ok(()),
        Expr::Eq(f, _) | Expr::In(f, _) | Expr::Contains(f, _) | Expr::IContains(f, _) => field(f),
        Expr::Compare(f, _, rhs) => {
            field(f)?;
            if let Operand::Column(other) = rhs {
                field(other)?;
            }
            Ok(())
        }
        Expr::And(a, b) | Expr::Or(a, b) => {
            condition(a, field)?;
            condition(b, field)
        }
        Expr::Not(a) => condition(a, field),
        Expr::Related { .. } => Err(Error::Invalid(
            "only local columns are allowed in CASE conditions",
        )),
    }
}

pub(super) fn assignments<M: Model>(
    sql: &mut Sql,
    dialect: Dialect,
    values: &[Assignment<M>],
) -> Result<()> {
    validate(values, false)?;
    for (i, Assignment(field, node, _)) in values.iter().enumerate() {
        if i > 0 {
            sql.push(", ");
        }
        sql.push(ident(field.column)).push(" = ");
        if dialect == Dialect::Sqlite && node.arithmetic() {
            // SQLite promotes overflowing integer arithmetic to REAL. Even
            // INT64_MIN - 1 can round back to a valid integer. Force a
            // datatype violation in the STRICT column for any such result.
            sql.push("CASE WHEN typeof(");
            node.render(field, sql, dialect)?;
            sql.push(") = 'real' THEN 'overflow' ELSE ");
            node.render(field, sql, dialect)?;
            sql.push(" END");
        } else {
            node.render(field, sql, dialect)?;
        }
    }
    Ok(())
}

impl<M: Model> Query<M> {
    pub(in crate::data) async fn update_where(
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
