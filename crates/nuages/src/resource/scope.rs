//! One report may take either a request selection or the resource of a
//! transaction. Keep the concrete source, including its authorization state.
use super::{Objects, Policy, ResourceQuery};
use crate::{
    Result,
    data::{Filter, HasColumns, Measures, Model, Order, Page, Selection},
};
use serde_json::Value;

mod sealed {
    pub trait Source {}
}

/// Shared reads on [Objects] and [ResourceQuery]. A report receives the
/// caller's already bound source. It cannot recover the underlying unscoped
/// query, replace membership or open another connection through this API.
///
/// ```no_run
/// use nuages::{ReadScope, prelude::*};
/// #[derive(Model)]
/// #[model(name = "shop.Stock", table = "stock")]
/// #[schema(fields(id, units))]
/// struct Stock { id: Key<Self>, units: i64 }
///
/// async fn totals(mut stock: impl ReadScope<Stock>) -> Result<(i64, Option<i64>)> {
///     stock.aggregate_with(|s| (s.id.count(), s.units.sum())).await
/// }
/// ```
///
/// Restrictions added before the call (including a request's parent key
/// and admin columns) remain in effect. Typed operations reject masked
/// inputs or results. Use [Self::page] for row-specific JSON output.
/// A shared function does not turn separate reads into a snapshot.
pub trait ReadScope<M: Model>: sealed::Source + Sized + Send {
    /// Add a condition on visible local columns.
    #[must_use]
    fn filter(self, condition: impl Into<Filter<M>>) -> Self;

    /// Append a visible sort key with the source's usual ordering rules.
    #[must_use]
    fn order_by(self, order: Order<M>) -> Self;

    crate::data::column_selectors!(for M);

    /// Read a page of projected JSON, including per-record field policies.
    fn page(&mut self, number: u32) -> impl Future<Output = Result<Page<Value>>> + Send;

    /// Read only the selected scalar columns.
    fn project_page<S: Selection<M>>(
        &mut self,
        columns: S,
        number: u32,
    ) -> impl Future<Output = Result<Page<S::Output>>> + Send;

    /// Reduce all matches, including any per-measure filters, in SQL.
    fn aggregate<A: Measures<M>>(
        &mut self,
        measures: A,
    ) -> impl Future<Output = Result<A::Output>> + Send;

    /// Return all groups in the typed keys' order.
    fn grouped<K: Selection<M>, A: Measures<M>>(
        &mut self,
        keys: K,
        measures: A,
    ) -> impl Future<Output = Result<Vec<(K::Output, A::Output)>>> + Send;

    /// Page groups after aggregation using the registered page size.
    fn grouped_page<K: Selection<M>, A: Measures<M>>(
        &mut self,
        keys: K,
        measures: A,
        number: u32,
    ) -> impl Future<Output = Result<Page<(K::Output, A::Output)>>> + Send;

    /// Choose a page's typed columns once from the model's column handles.
    fn project_page_with<S: Selection<M>>(
        &mut self,
        number: u32,
        select: impl FnOnce(&M::Columns) -> S,
    ) -> impl Future<Output = Result<Page<S::Output>>> + Send
    where
        M: HasColumns,
    {
        self.project_page(select(M::cols()), number)
    }

    /// Build a single reduction from the model's column handles.
    fn aggregate_with<A: Measures<M>>(
        &mut self,
        select: impl FnOnce(&M::Columns) -> A,
    ) -> impl Future<Output = Result<A::Output>> + Send
    where
        M: HasColumns,
    {
        self.aggregate(select(M::cols()))
    }

    /// Return all groups with keys and measures built together.
    fn grouped_with<K: Selection<M>, A: Measures<M>>(
        &mut self,
        select: impl FnOnce(&M::Columns) -> (K, A),
    ) -> impl Future<Output = Result<Vec<(K::Output, A::Output)>>> + Send
    where
        M: HasColumns,
    {
        let (keys, measures) = select(M::cols());
        self.grouped(keys, measures)
    }

    /// Return the group keys and measures from one column selector.
    fn grouped_page_with<K: Selection<M>, A: Measures<M>>(
        &mut self,
        number: u32,
        select: impl FnOnce(&M::Columns) -> (K, A),
    ) -> impl Future<Output = Result<Page<(K::Output, A::Output)>>> + Send
    where
        M: HasColumns,
    {
        let (keys, measures) = select(M::cols());
        self.grouped_page(keys, measures, number)
    }
}

// Do not reconstruct a Selection here. Each source owns its own snapshot,
// parent checks and membership refresh, then uses the same typed reader.
macro_rules! source {
    ($source:ident) => {
        impl<M: Policy<Site>, Site: 'static> sealed::Source for $source<'_, M, Site> {}
        impl<M: Policy<Site>, Site: 'static> ReadScope<M> for $source<'_, M, Site> {
            fn filter(self, condition: impl Into<Filter<M>>) -> Self {
                $source::filter(self, condition)
            }
            fn order_by(self, order: Order<M>) -> Self {
                $source::order_by(self, order)
            }
            async fn page(&mut self, number: u32) -> Result<Page<Value>> {
                $source::page(self, number).await
            }
            async fn project_page<S: Selection<M>>(
                &mut self,
                columns: S,
                number: u32,
            ) -> Result<Page<S::Output>> {
                $source::project_page(self, columns, number).await
            }
            async fn aggregate<A: Measures<M>>(&mut self, measures: A) -> Result<A::Output> {
                $source::aggregate(self, measures).await
            }
            async fn grouped<K: Selection<M>, A: Measures<M>>(
                &mut self,
                keys: K,
                measures: A,
            ) -> Result<Vec<(K::Output, A::Output)>> {
                $source::grouped(self, keys, measures).await
            }
            async fn grouped_page<K: Selection<M>, A: Measures<M>>(
                &mut self,
                keys: K,
                measures: A,
                number: u32,
            ) -> Result<Page<(K::Output, A::Output)>> {
                $source::grouped_page(self, keys, measures, number).await
            }
        }
    };
}
source!(Objects);
source!(ResourceQuery);
