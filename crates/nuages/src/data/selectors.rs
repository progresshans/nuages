//! Identical column syntax for storage, list views and resource reports.
//! Always delegate to the receiver's own filter and order path. A fresh model
//! query here would lose the parent's restrictions or the resource projection.

use super::{
    Column, MeasureOrder, Metric, MetricOrder, Order, Ordered, ProjectionOrder,
    paths::{FieldPath, Path},
};

mod sealed {
    pub trait Terms {}
}

/// One typed sort key or a tuple of keys in priority order. A projection
/// accepts columns and named results. A group also accepts measures.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Item", table = "item")]
/// struct Item { id: Key<Self>, name: String }
/// #[derive(Model)]
/// #[model(name = "shop.Sale", table = "sale")]
/// struct Sale { id: Key<Self> }
/// let _ = Item::query().order_by_expr((Item::NAME.asc(), Sale::ID.desc()));
/// ```
pub trait OrderTerms<T>: sealed::Terms {
    #[doc(hidden)]
    fn append_to(self, order: &mut Vec<T>);
}

macro_rules! term {
    ($key:ident => $($target:ident),+) => {
        impl<M> sealed::Terms for $key<M> {}
        $(
            impl<M> OrderTerms<$target<M>> for $key<M> {
                fn append_to(self, order: &mut Vec<$target<M>>) {
                    order.push(self.into());
                }
            }
        )+
    };
}
term!(Order => Order, ProjectionOrder, MeasureOrder);
term!(ProjectionOrder => ProjectionOrder, MeasureOrder);
term!(MeasureOrder => MeasureOrder);

impl<M, D> sealed::Terms for MetricOrder<M, D> {}
impl<M, D> OrderTerms<MetricOrder<M, D>> for MetricOrder<M, D> {
    fn append_to(self, order: &mut Vec<Self>) {
        order.push(self);
    }
}
impl<M, D> OrderTerms<MetricOrder<M, D>> for Order<M> {
    fn append_to(self, order: &mut Vec<MetricOrder<M, D>>) {
        order.push(self.into());
    }
}
impl<M, D, T: Ordered> sealed::Terms for Metric<M, D, T> {}
impl<M, D, T: Ordered> OrderTerms<MetricOrder<M, D>> for Metric<M, D, T> {
    fn append_to(self, order: &mut Vec<MetricOrder<M, D>>) {
        order.push(self.desc());
    }
}

// Directionless keys follow the same convention on typed and expression paths.
impl<M, T> sealed::Terms for Column<M, T> {}
impl<M, T, Out> OrderTerms<Out> for Column<M, T>
where
    Order<M>: Into<Out>,
{
    fn append_to(self, order: &mut Vec<Out>) {
        order.push(self.desc().into());
    }
}
impl<P: Path, T, const I: usize> sealed::Terms for FieldPath<P, T, I> {}
impl<P: Path, T: super::Store + 'static, Out, const I: usize> OrderTerms<Out> for FieldPath<P, T, I>
where
    Self: super::Projected<P::Root>,
    Order<P::Root>: Into<Out>,
{
    fn append_to(self, order: &mut Vec<Out>) {
        order.push(self.desc().into());
    }
}
// Dynamic sorts are assembled before replacing the order. Resource checks
// still validate every key, including the suffix after an explicit ID.
impl<M> sealed::Terms for &[Order<M>] {}
impl<M> OrderTerms<Order<M>> for &[Order<M>] {
    fn append_to(self, order: &mut Vec<Order<M>>) {
        order.extend_from_slice(self);
    }
}

macro_rules! tuple {
    ($($key:ident : $index:tt),+) => {
        impl<$($key: sealed::Terms),+> sealed::Terms for ($($key,)+) {}
        impl<T, $($key: OrderTerms<T>),+> OrderTerms<T> for ($($key,)+) {
            fn append_to(self, order: &mut Vec<T>) {
                $(self.$index.append_to(order);)+
            }
        }
    };
}
tuple!(A:0, B:1);
tuple!(A:0, B:1, C:2);
tuple!(A:0, B:1, C:2, D:3);
tuple!(A:0, B:1, C:2, D:3, E:4);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7);

// Projections own their result ordering in Options. Clearing their order
// must also stop inheriting any explicit order from the borrowed source.
macro_rules! order_methods {
    ($term:ty, source) => {
        $crate::data::order_methods!(@body $term, source;);
    };
    ($term:ty $(, $options:ident)?) => {
        $crate::data::order_methods!(@body $term $(, $options)?; $($options)?);
    };
    (@body $term:ty $(, $options:ident)?; $($inherited:ident)?) => {
        /// Replace the explicit order with a prepared key or tuple of keys.
        #[must_use]
        pub fn order_by_expr(self, order: impl $crate::data::OrderTerms<$term>) -> Self {
            let mut query = self.clear_ordering();
            order.append_to(&mut query.$($options.)?order);
            query
        }

        /// Drop explicit keys. The receiver's deterministic defaults still apply.
        #[must_use]
        pub fn clear_ordering(mut self) -> Self {
            self.$($options.)?order.clear();
            $(self.$inherited.inherit_order = false;)?
            self
        }
    };
}

macro_rules! sort_selectors {
    ($vis:vis for $model:ident => $result:ty) => {
        $crate::data::sort_selectors!($vis for $model => $result, $crate::data::Order<$model>);
    };
    ($vis:vis for $model:ident => $result:ty, $term:ty) => {
        /// Replace the order. A bare column sorts descending. Use a tuple
        /// for ties, and column.asc() for ascending order.
        #[must_use]
        $vis fn order_by<SortKeys>(self, keys: impl FnOnce(&<$model as $crate::data::HasColumns>::Filters) -> SortKeys) -> $result
        where $model: $crate::data::HasColumns, SortKeys: $crate::data::OrderTerms<$term> {
            self.order_by_expr(keys(<$model as $crate::data::HasColumns>::filter_columns()))
        }
    };
}

macro_rules! column_selectors {
    ($model:ident) => {
        $crate::data::order_methods!($crate::data::Order<$model>, source);
        $crate::data::column_selectors!(pub for $model);
    };
    ($vis:vis for $model:ident) => {
        /// Add a predicate built once from the model's typed columns.
        #[must_use]
        $vis fn filter<P>(
            self,
            predicate: impl FnOnce(&<$model as $crate::data::HasColumns>::Filters) -> P,
        ) -> Self
        where
            $model: $crate::data::HasColumns,
            P: Into<$crate::data::Filter<$model>>,
        {
            self.filter_expr(predicate(<$model as $crate::data::HasColumns>::filter_columns()))
        }

        /// Remove matching rows. Unknown (SQL NULL) is a non-match.
        /// The predicate cannot undo the input's scope or field restrictions.
        #[must_use]
        $vis fn exclude_expr(self, condition: impl Into<$crate::data::Filter<$model>>) -> Self {
            let condition: $crate::data::Filter<$model> = condition.into();
            self.filter_expr(condition.non_matches())
        }

        /// Build an exclusion once using this model's typed columns.
        #[must_use]
        $vis fn exclude<P>(
            self,
            predicate: impl FnOnce(&<$model as $crate::data::HasColumns>::Filters) -> P,
        ) -> Self
        where
            $model: $crate::data::HasColumns,
            P: Into<$crate::data::Filter<$model>>,
        {
            self.exclude_expr(predicate(<$model as $crate::data::HasColumns>::filter_columns()))
        }

        $crate::data::sort_selectors!($vis for $model => Self);
    };
}

// Evaluate the selector once, before opening a connection or constructing
// the future. The receiver keeps its own snapshot and authorization rules.
macro_rules! aggregate_selector {
    ($vis:vis for $model:ident $(, $mutable:ident)?) => {
        /// Reduce the matching rows in SQL. Select one measure or a tuple
        /// from the model's columns. Use [Self::aggregate_expr] for a
        /// previously constructed measure or tuple of measures.
        $vis fn aggregate<A: $crate::data::Measures<$model>>(
            &$($mutable)? self,
            select: impl FnOnce(&<$model as $crate::data::HasColumns>::Columns) -> A,
        ) -> impl Future<Output = $crate::Result<A::Output>> + Send
        where
            $model: $crate::data::HasColumns,
        {
            self.aggregate_expr(select(<$model as $crate::data::Model>::cols()))
        }
    };
}
// Model and single-source result starters always build the same unbound
// plan. Key lookups and cursors keep their distinct projection bounds.
macro_rules! direct_reads {
    ($model:ty => $plan:ty) => {
        /// Start a bounded query, including a direct await with no lookahead.
        fn limit(count: u32) -> $crate::data::BoundedRows<$model, $plan> {
            Self::query().limit(count)
        }

        /// Skip rows in the same deterministic order used by this result.
        fn offset(count: u32) -> $crate::data::BoundedRows<$model, $plan> {
            Self::query().offset(count)
        }

        /// Require exactly one match, distinguishing absence from duplicates.
        fn one() -> impl Future<Output = $crate::Result<Self>> + Send {
            async { Self::query().one().await }
        }

        fn first() -> impl Future<Output = $crate::Result<Option<Self>>> + Send {
            async { Self::query().first().await }
        }

        fn count() -> impl Future<Output = $crate::Result<i64>> + Send {
            async { Self::query().count().await }
        }

        fn exists() -> impl Future<Output = $crate::Result<bool>> + Send {
            async { Self::query().exists().await }
        }

        /// Collect every match. Prefer a range or a page for large tables.
        fn all() -> impl Future<Output = $crate::Result<Vec<Self>>> + Send {
            async { Self::query().all().await }
        }

        /// Read a one-based page, fetching one extra row to detect a next page.
        fn page(
            page: (u32, u32),
        ) -> impl Future<Output = $crate::Result<$crate::data::Page<Self>>> + Send {
            async move { Self::query().page(page).await }
        }
    };
}

pub(crate) use {
    aggregate_selector, column_selectors, direct_reads, order_methods, sort_selectors,
};
