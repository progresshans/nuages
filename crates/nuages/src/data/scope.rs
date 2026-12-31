//! Shared query composition. QueryScope only refines its source. Named reads
//! keep the source's projection, authorization and connection.

use super::{
    Filter, FromQuery, HasColumns, Measures, Model, Order, OrderTerms, QuerySet, Selected,
};
use crate::{ReadScope, Result};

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

/// Capability available to named projections and shared aggregates. A
/// projected result cannot change its selection or reopen its source.
#[doc(hidden)]
pub trait NamedRead<M: Model>: QueryScope<M> + Send {
    // Terminals enforce FromQuery on storage and FlatProjection on resources.
    // The output carries the exact receiver, including its borrow.
    fn select<V: FromQuery<M>>(self) -> Selected<M, V, Self> {
        Selected::from_source(self)
    }

    fn aggregate<A: Measures<M>>(
        self,
        select: impl FnOnce(&M::Columns) -> A,
    ) -> impl Future<Output = Result<A::Output>> + Send
    where
        M: HasColumns,
    {
        self.aggregate_expr(select(M::cols()))
    }

    fn aggregate_expr<A: Measures<M>>(
        self,
        values: A,
    ) -> impl Future<Output = Result<A::Output>> + Send;
}

impl<M: Model> NamedRead<M> for QuerySet<M> {
    async fn aggregate_expr<A: Measures<M>>(self, values: A) -> Result<A::Output> {
        QuerySet::<M>::aggregate_expr(&self, values).await
    }
}

impl<M: Model, Q: ReadScope<M>> NamedRead<M> for Q {
    async fn aggregate_expr<A: Measures<M>>(mut self, values: A) -> Result<A::Output> {
        <Q as ReadScope<M>>::aggregate_expr(&mut self, values).await
    }
}
