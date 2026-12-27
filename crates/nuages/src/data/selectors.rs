//! Identical column syntax for storage, list views and resource reports.
//! Always delegate to the receiver's own filter and order path. A fresh model
//! query here would lose the parent's restrictions or the resource projection.

macro_rules! column_selectors {
    ($model:ident) => {
        $crate::data::column_selectors!(pub for $model);

        /// Replace all explicit sort keys. Further `order_by` calls append.
        #[must_use]
        pub fn reorder_by(mut self, order: $crate::data::Order<$model>) -> Self {
            self.order.clear();
            self.order_by(order)
        }
    };
    ($vis:vis for $model:ident) => {
        /// Add a predicate built once from the model's typed columns.
        #[must_use]
        $vis fn filter_with<P>(
            self,
            predicate: impl FnOnce(&<$model as $crate::data::HasColumns>::Columns) -> P,
        ) -> Self
        where
            $model: $crate::data::HasColumns,
            P: Into<$crate::data::Filter<$model>>,
        {
            self.filter(predicate($model::cols()))
        }

        /// Append an ascending sort key, just like `order_by(column.asc())`.
        #[must_use]
        $vis fn asc<T>(
            self,
            field: impl FnOnce(
                &<$model as $crate::data::HasColumns>::Columns,
            ) -> $crate::data::Column<$model, T>,
        ) -> Self
        where
            $model: $crate::data::HasColumns,
        {
            self.order_by(field($model::cols()).asc())
        }

        /// Append a descending sort key, just like `order_by(column.desc())`.
        #[must_use]
        $vis fn desc<T>(
            self,
            field: impl FnOnce(
                &<$model as $crate::data::HasColumns>::Columns,
            ) -> $crate::data::Column<$model, T>,
        ) -> Self
        where
            $model: $crate::data::HasColumns,
        {
            self.order_by(field($model::cols()).desc())
        }
    };
}
pub(crate) use column_selectors;
