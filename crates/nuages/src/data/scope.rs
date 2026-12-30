//! Shared query composition. Executing a read is deliberately not part of
//! this interface: a resource keeps its own projection and authorization.

use super::{Filter, Model, Order, OrderTerms, QuerySet};

// This module is private. Only framework receivers can participate.
pub trait Source<M> {}

/// The operations a named query can use on a [QuerySet], [super::Selected],
/// [crate::Objects] or [crate::ResourceQuery]. Every operation returns the same
/// source. For resource reads, visible columns are checked at execution.
/// [crate::ReadScope] adds the operations that require a bound resource.
pub trait QueryScope<M: Model>: Source<M> + Sized {
    /// Add a condition to the existing scope.
    #[must_use]
    fn filter_expr(self, condition: impl Into<Filter<M>>) -> Self;

    /// Replace explicit sort keys, keeping the source's predicates.
    #[must_use]
    fn order_by_expr(self, order: impl OrderTerms<Order<M>>) -> Self;

    /// Restore the receiver's default order.
    #[must_use]
    fn clear_ordering(self) -> Self;

    crate::data::column_selectors!(for M);
}

// Call each concrete receiver's own methods, never construct a QuerySet from
// another source. The receiver retains its resource, actor and connection.
macro_rules! scope_methods {
    ($model:ident) => {
        fn filter_expr(self, condition: impl Into<$crate::data::Filter<$model>>) -> Self {
            Self::filter_expr(self, condition)
        }
        fn order_by_expr(
            self,
            order: impl $crate::data::OrderTerms<$crate::data::Order<$model>>,
        ) -> Self {
            Self::order_by_expr(self, order)
        }
        fn clear_ordering(self) -> Self {
            Self::clear_ordering(self)
        }
    };
}
pub(crate) use scope_methods;

impl<M: Model> Source<M> for QuerySet<M> {}
impl<M: Model> QueryScope<M> for QuerySet<M> {
    scope_methods!(M);
}
