//! Identical column syntax for storage, list views and resource reports.
//! Always delegate to the receiver's own filter and order path. A fresh model
//! query here would lose the parent's restrictions or the resource projection.

use super::{MeasureOrder, Order, ProjectionOrder};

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
/// let _ = Item::query().order_by((Item::NAME.asc(), Sale::ID.desc()));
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
        /// Replace the explicit order with a key or a tuple of keys.
        /// Use [Self::then_by] to break ties without losing previous keys.
        #[must_use]
        pub fn order_by(self, order: impl $crate::data::OrderTerms<$term>) -> Self {
            self.clear_ordering().then_by(order)
        }

        /// Append a key or a tuple of keys to the current explicit order.
        #[must_use]
        pub fn then_by(mut self, order: impl $crate::data::OrderTerms<$term>) -> Self {
            order.append_to(&mut self.$($options.)?order);
            self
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
        $crate::data::sort_selectors!($vis for $model => $result, asc, order_by, asc,
            "Replace the order with this column ascending.");
        $crate::data::sort_selectors!($vis for $model => $result, desc, order_by, desc,
            "Replace the order with this column descending.");
        $crate::data::sort_selectors!($vis for $model => $result, then_asc, then_by, asc,
            "Break ties with this column ascending.");
        $crate::data::sort_selectors!($vis for $model => $result, then_desc, then_by, desc,
            "Break ties with this column descending.");
    };
    ($vis:vis for $model:ident => $result:ty, $method:ident, $apply:ident, $direction:ident, $doc:literal) => {
        #[doc = $doc]
        #[must_use]
        $vis fn $method<T>(
            self,
            field: impl FnOnce(
                &<$model as $crate::data::HasColumns>::Columns,
            ) -> $crate::data::Column<$model, T>,
        ) -> $result
        where
            $model: $crate::data::HasColumns,
        {
            self.$apply(field($model::cols()).$direction())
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
pub(crate) use {aggregate_selector, column_selectors, order_methods, sort_selectors};
