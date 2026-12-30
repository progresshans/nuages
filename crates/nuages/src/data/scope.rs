//! Shared query composition. Executing a read is deliberately not part of
//! this interface: a resource keeps its own projection and authorization.

use super::{Filter, Model, Order, OrderTerms, Query};

/// A reusable, typed query plan. [Query] is the same type. Building the
/// plan never acquires a connection or caches result rows.
///
/// `#[queryset(ModelName)]` defines an extension trait and model entry
/// points. Import the trait to chain its methods outside this module.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// struct Product { id: Key<Self>, active: bool, stock: i64 }
///
/// #[queryset(Product)]
/// impl ProductQueries {
///     pub fn available(self) -> Self {
///         self.filter(|p| p.active & p.stock.gt(0))
///     }
///
///     pub fn scarce(self, maximum: i64) -> Self {
///         self.available().filter(|p| p.stock.lte(maximum))
///     }
/// }
///
/// let all: QuerySet<Product> = Product::available();
/// let selected = Product::filter(|p| p.stock.lt(10)).available();
/// let limited = Product::scarce(2).desc(|p| p.stock);
/// ```
///
/// Built-in names are reserved because a by-value method can hide a
/// borrowed read, even on a generic [crate::ReadScope]. The declaration
/// itself is rejected before a caller can accidentally change the query.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Item", table = "item")]
/// struct Item { id: Key<Self> }
/// #[queryset(Item)]
/// impl ItemQueries {
///     fn count(self) -> Self { self }
/// }
/// ```
///
/// Fields and free functions may still use these names. A helper generic
/// over [QueryScope] can preserve the source and its existing conditions.
///
/// ```
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Item", table = "item")]
/// struct Item { id: Key<Self>, count: i64, select: bool }
///
/// fn count<Q: QueryScope<Item>>(items: Q, minimum: i64) -> Q {
///     items.filter_expr(Item::COUNT.gte(minimum))
/// }
///
/// #[queryset(Item)]
/// impl ItemQueries {
/// #   #[cfg(any())]
/// #   pub fn count(self) -> Self { self }
///     pub fn with_count(self, minimum: i64) -> Self {
///         count(self, minimum)
///     }
/// }
///
/// let items = Item::filter(|i| i.select).with_count(3);
/// let ordered = Item::with_count(5).desc(|i| i.count);
/// async fn total(items: impl ReadScope<Item>) -> Result<i64> {
///     items.with_count(3).count().await
/// }
/// ```
///
/// A named query must work on the caller's source. It cannot replace
/// a resource or an already filtered branch with a new storage query.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// struct Product { id: Key<Self> }
/// #[queryset(Product)]
/// impl ProductQueries {
///     pub fn unrestricted(self) -> Self { Product::query() }
/// }
/// ```
pub type QuerySet<M> = Query<M>;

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
    fn order_by(self, order: impl OrderTerms<Order<M>>) -> Self;

    /// Break ties with one or more additional keys.
    #[must_use]
    fn then_by(self, order: impl OrderTerms<Order<M>>) -> Self;

    /// Restore the receiver's default order.
    #[must_use]
    fn clear_ordering(self) -> Self;

    crate::data::column_selectors!(for M);
}

// Call each concrete receiver's own methods, never construct a Query from
// another source. The receiver retains its resource, actor and connection.
macro_rules! scope_methods {
    ($model:ident) => {
        fn filter_expr(self, condition: impl Into<$crate::data::Filter<$model>>) -> Self {
            Self::filter_expr(self, condition)
        }
        fn order_by(
            self,
            order: impl $crate::data::OrderTerms<$crate::data::Order<$model>>,
        ) -> Self {
            Self::order_by(self, order)
        }
        fn then_by(
            self,
            order: impl $crate::data::OrderTerms<$crate::data::Order<$model>>,
        ) -> Self {
            Self::then_by(self, order)
        }
        fn clear_ordering(self) -> Self {
            Self::clear_ordering(self)
        }
    };
}
pub(crate) use scope_methods;

impl<M: Model> Source<M> for Query<M> {}
impl<M: Model> QueryScope<M> for Query<M> {
    scope_methods!(M);
}
