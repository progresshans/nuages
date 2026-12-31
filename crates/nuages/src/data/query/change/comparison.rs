//! Conditions on computed values use the same boolean tree as other filters.
use super::*;
use std::ops::{BitAnd, BitOr};

// Only a non-nullable flag can stand alone. Optional flags keep their
// explicit equality and is_null() semantics.
impl<M> From<Column<M, bool>> for Filter<M> {
    fn from(flag: Column<M, bool>) -> Self {
        flag.eq(true)
    }
}

impl<M> std::ops::Not for Column<M, bool> {
    type Output = Filter<M>;
    fn not(self) -> Self::Output {
        self.eq(false)
    }
}

impl<M, P: Into<Filter<M>>> BitAnd<P> for Column<M, bool> {
    type Output = Filter<M>;
    fn bitand(self, rhs: P) -> Self::Output {
        self.eq(true) & rhs
    }
}

impl<M, P: Into<Filter<M>>> BitOr<P> for Column<M, bool> {
    type Output = Filter<M>;
    fn bitor(self, rhs: P) -> Self::Output {
        self.eq(true) | rhs
    }
}

impl<M, P: Into<Filter<M>>> BitAnd<P> for Filter<M> {
    type Output = Self;
    fn bitand(self, rhs: P) -> Self {
        self.and(rhs.into())
    }
}
impl<M, P: Into<Filter<M>>> BitOr<P> for Filter<M> {
    type Output = Self;
    fn bitor(self, rhs: P) -> Self {
        self.or(rhs.into())
    }
}

impl<M> Filter<M> {
    /// SQL truth, including unknown for a comparison with NULL. Use
    /// `.coalesce(false)` when the application wants a definite flag.
    pub fn expr(self) -> ValueExpr<M, Option<bool>> {
        ValueExpr::new(Node::Boolean(self.0))
    }
}

pub(in crate::data::query) struct Comparison {
    left: Node,
    op: Compare,
    right: Option<Node>,
    kind: Kind,
    check: fn(&'static Field) -> Result<()>,
}

impl Comparison {
    pub(in crate::data::query) fn visit_local(
        &self,
        visit: &mut dyn FnMut(&'static Field) -> Result<()>,
    ) -> Result<()> {
        self.left.visit_local(visit)?;
        if let Some(right) = &self.right {
            right.visit_local(visit)?;
        }
        Ok(())
    }

    pub(in crate::data::query) fn render(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
    ) -> Result<()> {
        let mut check = self.check;
        self.visit_local(&mut check)?;
        if matches!(self.kind, Kind::Pg(_)) && self.right.is_some() {
            return Err(Error::Invalid("use a native PostgreSQL column comparison"));
        }
        if self.kind == Kind::Document && self.right.is_some() {
            return Err(Error::Invalid("JSON document comparison"));
        }
        self.left.render(sql, dialect, level, self.kind)?;
        match &self.right {
            Some(node) => {
                sql.push(self.op.sql());
                node.render(sql, dialect, level, self.kind)?;
            }
            None => {
                sql.push(if self.op == Compare::Eq {
                    " IS NULL"
                } else {
                    " IS NOT NULL"
                });
            }
        }
        Ok(())
    }
}

impl<M: Model, T: Store> ValueExpr<M, T> {
    fn test(self, op: Compare, right: Option<Node>) -> Filter<M> {
        Filter::new(Expr::Computed(Box::new(Comparison {
            left: self.node,
            op,
            right,
            kind: T::KIND,
            check: readable::<M>,
        })))
    }

    fn equality(self, op: Compare, value: impl QueryLiteral<T>) -> Filter<M> {
        let scalar = value.into_literal().scalar();
        self.test(
            op,
            (scalar != Scalar::Null).then_some(Node::Literal(scalar)),
        )
    }

    pub fn eq(self, value: impl QueryLiteral<T>) -> Filter<M> {
        self.equality(Compare::Eq, value)
    }
    pub fn ne(self, value: impl QueryLiteral<T>) -> Filter<M> {
        self.equality(Compare::Ne, value)
    }
}

impl<M: Model, T: Store> ValueExpr<M, Option<T>> {
    pub fn is_null(self) -> Filter<M> {
        self.test(Compare::Eq, None)
    }
    pub fn is_not_null(self) -> Filter<M> {
        self.test(Compare::Ne, None)
    }
}

impl<M: Model, T: Ordered> ValueExpr<M, T> {
    /// Compare expressions of the same type. SQL NULL remains unknown.
    pub fn compare_expr(self, op: Compare, rhs: impl Into<Self>) -> Filter<M> {
        self.test(op, Some(rhs.into().node))
    }
    pub fn lt(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.test(
            Compare::Lt,
            Some(Node::Literal(value.into_literal().scalar())),
        )
    }
    pub fn lte(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.test(
            Compare::Lte,
            Some(Node::Literal(value.into_literal().scalar())),
        )
    }
    pub fn gt(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.test(
            Compare::Gt,
            Some(Node::Literal(value.into_literal().scalar())),
        )
    }
    pub fn gte(self, value: impl QueryLiteral<T::Bound>) -> Filter<M> {
        self.test(
            Compare::Gte,
            Some(Node::Literal(value.into_literal().scalar())),
        )
    }
}
