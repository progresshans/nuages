//! One report may take either a request selection or the resource of a
//! transaction. Keep the concrete source, including its authorization state.
use super::{Objects, Policy, ResourceQuery};
use crate::{
    Result,
    data::{
        BoundedRows, Bounds, Column, CursorKey, CursorPage, Filter, FlatProjection, FromQuery,
        Groups, HasColumns, KeyedPage, Measures, Model, Page, ProjectionWindow, QueryScope,
        QuerySource, Relation, Selected, Selection, Store,
    },
};
use serde_json::Value;
use std::collections::HashMap;

mod values;
pub(super) use values::ValueWindow;

/// Numbered reads on registered resources accept a one-based page number
/// or a `(number, size)` pair. The resource's page size is both the default
/// and the maximum. An invalid size fails instead of truncating results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRequest {
    pub number: u32,
    pub size: Option<u32>,
}

impl From<u32> for PageRequest {
    fn from(number: u32) -> Self {
        Self { number, size: None }
    }
}

impl From<(u32, u32)> for PageRequest {
    fn from((number, size): (u32, u32)) -> Self {
        Self {
            number,
            size: Some(size),
        }
    }
}

impl PageRequest {
    pub(super) fn window(self, maximum: u32) -> Result<crate::data::ListWindow> {
        let size = self.size.unwrap_or(maximum);
        if size > maximum {
            return Err(crate::Error::Invalid("limit exceeds resource page size"));
        }
        crate::data::ListWindow::page(self.number, size)
    }
}

mod sealed {
    use super::ValueWindow;
    use crate::{
        Result,
        data::{FlatProjection, FromQuery, Model, Page, Selection},
    };
    // Preserve the borrow of the request or the active transaction. No
    // request-bound future is promoted to 'static for IntoFuture.
    pub trait Source {
        type Entity: Model;
        type RangeFuture<V: Send + 'static>: Future<Output = crate::Result<Vec<V>>> + Send;
        fn collect_range(
            self,
            limit: Option<u32>,
            offset: Option<u32>,
        ) -> Self::RangeFuture<serde_json::Value>;
        fn collect_typed<V: FromQuery<Self::Entity> + FlatProjection<Self::Entity>>(
            self,
            limit: Option<u32>,
            offset: Option<u32>,
        ) -> Self::RangeFuture<V>;
        fn collect_values<S: Selection<Self::Entity> + 'static>(
            self,
            columns: S,
            distinct: bool,
            window: ValueWindow,
        ) -> Self::RangeFuture<S::Output>;

        fn value_page<S: Selection<Self::Entity>>(
            &mut self,
            columns: S,
            distinct: bool,
            window: ValueWindow,
        ) -> impl Future<Output = Result<Page<S::Output>>> + Send;

        fn value_cardinality<S: Selection<Self::Entity>>(
            &mut self,
            columns: S,
            distinct: bool,
            probe: bool,
        ) -> impl Future<Output = Result<i64>> + Send;

        fn read_range(
            &mut self,
            limit: Option<u32>,
            offset: Option<u32>,
        ) -> impl Future<Output = crate::Result<Vec<serde_json::Value>>> + Send;
    }
}

/// A final range over a visible resource. Apply ordering and filters before
/// setting the range. This has neither a write path nor an unbounded count.
#[must_use]
pub struct ReadRange<M, Q>(BoundedRows<M, Q>);

impl<M: Model, Q: ReadScope<M>> ReadRange<M, Q> {
    /// Set or replace the maximum, retaining the offset.
    pub fn limit(self, count: u32) -> Self {
        Self(self.0.limit(count))
    }

    /// Skip visible rows, replacing any previous offset.
    pub fn offset(self, count: u32) -> Self {
        Self(self.0.offset(count))
    }

    /// Return the visible slice without a next-page probe. A limit is
    /// required, at most the registered page size. Zero selects no rows.
    pub async fn all(&mut self) -> Result<Vec<Value>> {
        let bounds = self.0.bounds;
        self.0.query.read_range(bounds.limit, bounds.offset).await
    }
}

/// Shared reads on [Objects] and [ResourceQuery]. A report receives the
/// caller's already bound source. It cannot recover the underlying unscoped
/// query, replace membership or open another connection through this API.
///
/// ```no_run
/// use nuages::prelude::*;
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
pub trait ReadScope<M: Model>: sealed::Source<Entity = M> + QueryScope<M> + Send {
    /// Read a filtered branch, leaving this scope reusable. The branch
    /// keeps the same connection or request and all prior restrictions.
    #[must_use]
    fn refine(&mut self, condition: Filter<M>) -> impl ReadScope<M> + '_;

    /// A projected row by its model key. Missing and individually hidden
    /// keys return NotFound. A projection that excludes the key is forbidden.
    fn get(&mut self, id: M::Id) -> impl Future<Output = Result<Value>> + Send;

    /// One position per key, preserving order and duplicates. Missing or
    /// individually hidden keys yield None. The source owns batching.
    fn get_many(
        &mut self,
        ids: &[M::Id],
    ) -> impl Future<Output = Result<Vec<Option<Value>>>> + Send;

    /// Require exactly one visible projection. Detect duplicates before
    /// loading related collections or expanding nested references.
    fn one(&mut self) -> impl Future<Output = Result<Value>> + Send;

    /// The first visible projection in the current order, if any.
    fn first(&mut self) -> impl Future<Output = Result<Option<Value>>> + Send;

    /// Count visible matches without fetching a page.
    fn count(&mut self) -> impl Future<Output = Result<i64>> + Send;

    /// Check for a visible match, respecting row-specific filters.
    fn exists(&mut self) -> impl Future<Output = Result<bool>> + Send;

    /// Keep up to `count` visible rows. An explicit limit, no greater
    /// than this resource's page size, is required before calling `all`.
    fn limit(self, count: u32) -> ReadRange<M, Self> {
        ReadRange(BoundedRows::new(self).limit(count))
    }

    /// Skip the first `count` visible rows after applying row-level access.
    /// Combine with [Self::limit] to read an exact range.
    fn offset(self, count: u32) -> ReadRange<M, Self> {
        ReadRange(BoundedRows::new(self).offset(count))
    }

    /// Read a page of projected JSON, including per-record field policies.
    /// Pass the one-based page number, or `(number, size)` to request a
    /// smaller page. The same [PageRequest] is accepted for typed pages,
    /// keyed pages and grouped results.
    fn page(
        &mut self,
        number: impl Into<PageRequest> + Send,
    ) -> impl Future<Output = Result<Page<Value>>> + Send;

    /// Retain each public parent key for batched [KeyedPage::prefetch] or
    /// [KeyedPage::prefetch_with]. An omitted or individually masked parent
    /// key forbids this operation. Ordinary projected pages remain available.
    fn load_page(
        &mut self,
        number: impl Into<PageRequest> + Send,
    ) -> impl Future<Output = Result<KeyedPage<M, Value>>> + Send;

    /// Continue from a signed position. Every sort key, including the
    /// primary key, must have row-independent visibility.
    fn cursor_page(
        &mut self,
        key: &CursorKey,
        after: Option<&str>,
    ) -> impl Future<Output = Result<CursorPage<Value>>> + Send;

    /// Read the first projected page per visible nested parent.
    fn prefetch<T: Model>(
        &mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        parents: &[T::Id],
        size: u32,
    ) -> impl Future<Output = Result<HashMap<T::Id, Page<Value>>>> + Send;

    /// Reduce visible child rows per parent on this source's connection.
    /// Missing, inaccessible and empty groups share the same `None` result.
    fn aggregate_for<T: Model, A: Measures<M>>(
        &mut self,
        via: Column<M, impl Relation<T> + Store + Send + 'static>,
        parents: &[T::Id],
        measures: A,
    ) -> impl Future<Output = Result<HashMap<T::Id, Option<A::Output>>>> + Send;

    /// Read only the selected scalar columns.
    fn project_page<S: Selection<M>>(
        &mut self,
        columns: S,
        number: impl Into<PageRequest> + Send,
    ) -> impl Future<Output = Result<Page<S::Output>>> + Send;

    /// Select visible scalar columns without leaving the request or
    /// transaction. Fetch a page or a range within the resource's limit.
    fn values<S: Selection<M>>(
        self,
        select: impl FnOnce(&M::Columns) -> S,
    ) -> crate::data::ValueRows<M, S, Self>
    where
        M: HasColumns,
    {
        crate::data::ValueRows::from_columns(self, select(M::cols()))
    }

    /// Select a fixed, visible result while preserving this source's authorization,
    /// parent scope, organization, and ordering. Continue with a named filter,
    /// a numbered or cursor page, a single row, or a range up to the page size.
    ///
    /// ```no_run
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name = "catalog.Item", table = "catalog_item")]
    /// #[schema(fields(id, name))]
    /// struct Item { id: Key<Self>, name: String }
    /// projection!(Card for Item { name });
    /// async fn cards(items: impl ReadScope<Item>) -> Result<Page<Card>> {
    ///     items.select::<Card>().asc(|i| i.name).page(1).await
    /// }
    /// ```
    fn select<V: FromQuery<M> + FlatProjection<M>>(self) -> Selected<M, V, Self> {
        Selected::new(self)
    }

    #[doc(hidden)]
    fn __project_many<V: FromQuery<M> + FlatProjection<M>>(
        &mut self,
        ids: &[M::Id],
    ) -> impl Future<Output = Result<Vec<Option<V>>>> + Send;

    #[doc(hidden)]
    fn __project_window<S: Selection<M>>(
        &mut self,
        columns: S,
        window: ProjectionWindow,
    ) -> impl Future<Output = Result<Page<S::Output>>> + Send;

    #[doc(hidden)]
    fn __project_cursor<S: Selection<M>>(
        &mut self,
        columns: S,
        key: &CursorKey,
        after: Option<&str>,
    ) -> impl Future<Output = Result<CursorPage<S::Output>>> + Send;

    /// Select named, visible scalar columns within the registered page size.
    /// Use a [`FromQuery`](trait@FromQuery) struct without joined or prefetched relations.
    /// The ordinary typed projection checks every column before any value
    /// reaches the result constructor. Use [Self::page] for dynamic masks
    /// or nested resources.
    ///
    /// ```no_run
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name = "catalog.Item", table = "catalog_item")]
    /// #[schema(fields(id, name))]
    /// struct Item { id: Key<Self>, name: String }
    /// #[derive(FromQuery)]
    /// #[from_query(Item)]
    /// struct Card { name: String }
    /// async fn cards(mut items: impl ReadScope<Item>) -> Result<Page<Card>> {
    ///     items.page_as::<Card>(1).await
    /// }
    /// ```
    fn page_as<V: FromQuery<M> + FlatProjection<M>>(
        &mut self,
        number: impl Into<PageRequest> + Send,
    ) -> impl Future<Output = Result<Page<V>>> + Send {
        // Never call FromQuery::__page here. Its raw query path has no
        // resource projection, namespace or actor-specific field mask.
        async move {
            let fields = V::__fields();
            let page = self.project_page(fields.columns, number).await?;
            Ok(page.map(fields.build))
        }
    }

    /// Reduce all matches, including any per-measure filters, in SQL.
    fn aggregate<A: Measures<M>>(
        &mut self,
        measures: A,
    ) -> impl Future<Output = Result<A::Output>> + Send;

    /// Build an ordered report over visible keys. An aggregate used in
    /// HAVING or sorting needs the same access as a returned measure.
    /// The resource retains its row filters, organization and page size.
    fn group_by<K: Selection<M>>(self, keys: K) -> Groups<M, K, Self> {
        Groups::new(self, keys)
    }

    #[doc(hidden)]
    fn __groups<K: Selection<M>, A: Measures<M>>(
        &mut self,
        group: Groups<M, K, (), A>,
        number: Option<PageRequest>,
    ) -> impl Future<Output = Result<Page<(K::Output, A::Output)>>> + Send;

    /// Return all groups in the typed keys' order.
    fn grouped<K: Selection<M>, A: Measures<M>>(
        &mut self,
        keys: K,
        measures: A,
    ) -> impl Future<Output = Result<Vec<(K::Output, A::Output)>>> + Send;

    /// Page groups after aggregation at the default or a smaller size.
    fn grouped_page<K: Selection<M>, A: Measures<M>>(
        &mut self,
        keys: K,
        measures: A,
        number: impl Into<PageRequest> + Send,
    ) -> impl Future<Output = Result<Page<(K::Output, A::Output)>>> + Send;

    /// Choose a page's typed columns once from the model's column handles.
    fn project_page_with<S: Selection<M>>(
        &mut self,
        number: impl Into<PageRequest> + Send,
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
        number: impl Into<PageRequest> + Send,
        select: impl FnOnce(&M::Columns) -> (K, A),
    ) -> impl Future<Output = Result<Page<(K::Output, A::Output)>>> + Send
    where
        M: HasColumns,
    {
        let (keys, measures) = select(M::cols());
        self.grouped_page(keys, measures, number)
    }
}

// These terminals only accept scalar fields and never call FromQuery::__page,
// which would need a raw transaction and would bypass the caller's projection.
impl<M: Model, V: FromQuery<M> + FlatProjection<M>, Q: ReadScope<M>> Selected<M, V, Q> {
    /// Narrow a borrowed branch, preserving the source for subsequent reads.
    pub fn refine(
        &mut self,
        condition: impl Into<Filter<M>>,
    ) -> Selected<M, V, impl ReadScope<M> + '_> {
        self.source.refine(condition.into()).select::<V>()
    }

    /// Read a numbered page at the default or a smaller size, with lookahead.
    pub fn page(
        &mut self,
        number: impl Into<PageRequest> + Send,
    ) -> impl Future<Output = Result<Page<V>>> + Send {
        self.source.page_as::<V>(number)
    }

    /// Return the first visible match without fetching a whole page.
    pub async fn first(&mut self) -> Result<Option<V>> {
        let bounds = Bounds {
            limit: Some(1),
            offset: None,
        };
        Ok(self
            .window(ProjectionWindow::rows(bounds))
            .await?
            .items
            .pop())
    }

    /// A typed single read still requires visibility of the key.
    pub async fn get(&mut self, id: M::Id) -> Result<V> {
        let id_column = Column::<M, M::Id>::__new(M::field("id")?);
        self.refine(id_column.eq(id)).one().await
    }

    /// Return one position per supplied key, with `None` for missing or
    /// filtered records. As with [ReadScope::get_many], the mount must expose
    /// the key even if the fixed result omits it. Explicit key batches are
    /// independent of the page size. Row-dependent output masks require JSON.
    pub async fn get_many(&mut self, ids: &[M::Id]) -> Result<Vec<Option<V>>> {
        self.source.__project_many::<V>(ids).await
    }

    /// Require one matching record and detect duplicates at the SQL boundary.
    pub async fn one(&mut self) -> Result<V> {
        self.window(ProjectionWindow::page(1, 1))
            .await?
            .exactly_one()
    }

    async fn window(&mut self, window: ProjectionWindow) -> Result<Page<V>> {
        let fields = V::__fields();
        let page = self.source.__project_window(fields.columns, window).await?;
        Ok(page.map(fields.build))
    }

    /// Continue in this mount's order. The sort keys must be visible,
    /// even when the result struct does not include them.
    pub async fn cursor_page(
        &mut self,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<V>> {
        let fields = V::__fields();
        let page = self
            .source
            .__project_cursor(fields.columns, key, after)
            .await?;
        Ok(page.map(fields.build))
    }
}

impl<M: Model, V: FromQuery<M> + FlatProjection<M>, Q: ReadScope<M>>
    BoundedRows<M, Selected<M, V, Q>>
{
    /// An explicit limit up to the resource page size is required. A larger
    /// range is rejected rather than silently truncating a report.
    pub async fn all(&mut self) -> Result<Vec<V>> {
        Ok(self
            .query
            .window(ProjectionWindow::rows(self.bounds))
            .await?
            .items)
    }
}

impl<M: Model, K: Selection<M>, Q: ReadScope<M>, A: Measures<M>> Groups<M, K, Q, A> {
    /// Reduce the authorized selection in one grouped query.
    pub async fn all(self) -> Result<Vec<(K::Output, A::Output)>> {
        let (mut source, groups) = self.split();
        Ok(source.__groups(groups, None).await?.items)
    }

    /// Page final groups within the resource's configured maximum.
    pub async fn page(
        self,
        number: impl Into<PageRequest> + Send,
    ) -> Result<Page<(K::Output, A::Output)>> {
        let (mut source, groups) = self.split();
        source.__groups(groups, Some(number.into())).await
    }
}

// Do not reconstruct a Selection here. Each source owns its own snapshot,
// parent checks and membership refresh, then uses the same typed reader.
macro_rules! source {
    ($source:ident) => {
        impl<'a, M: Policy<Site>, Site: 'static> sealed::Source for $source<'a, M, Site> {
            type Entity = M;
            type RangeFuture<V: Send + 'static> =
                std::pin::Pin<Box<dyn Future<Output = Result<Vec<V>>> + Send + 'a>>;
            fn collect_range(
                mut self,
                limit: Option<u32>,
                offset: Option<u32>,
            ) -> Self::RangeFuture<Value> {
                Box::pin(async move { self.read_range(limit, offset).await })
            }
            fn collect_typed<V: FromQuery<M> + FlatProjection<M>>(
                self,
                limit: Option<u32>,
                offset: Option<u32>,
            ) -> Self::RangeFuture<V> {
                Box::pin(async move {
                    let mut rows = Selected::<M, V, _>::new(self);
                    Ok(rows
                        .window(ProjectionWindow::rows(Bounds { limit, offset }))
                        .await?
                        .items)
                })
            }
            fn collect_values<S: Selection<M> + 'static>(
                mut self,
                columns: S,
                distinct: bool,
                window: ValueWindow,
            ) -> Self::RangeFuture<S::Output> {
                Box::pin(async move { Ok(self.value_page(columns, distinct, window).await?.items) })
            }

            async fn value_page<S: Selection<M>>(
                &mut self,
                columns: S,
                distinct: bool,
                window: ValueWindow,
            ) -> Result<Page<S::Output>> {
                $source::project_values(self, columns, distinct, window).await
            }

            async fn value_cardinality<S: Selection<M>>(
                &mut self,
                columns: S,
                distinct: bool,
                probe: bool,
            ) -> Result<i64> {
                $source::project_cardinality(self, columns, distinct, probe).await
            }
            async fn read_range(
                &mut self,
                limit: Option<u32>,
                offset: Option<u32>,
            ) -> Result<Vec<Value>> {
                $source::visible_rows(self, Bounds { limit, offset }).await
            }
        }
        impl<M: Policy<Site>, Site: 'static> QuerySource<M> for $source<'_, M, Site> {}
        impl<M: Policy<Site>, Site: 'static> QueryScope<M> for $source<'_, M, Site> {
            crate::data::scope_methods!(M);
        }
        impl<M: Policy<Site>, Site: 'static> ReadScope<M> for $source<'_, M, Site> {
            fn refine(&mut self, condition: Filter<M>) -> impl ReadScope<M> + '_ {
                $source::refine(self, condition)
            }
            async fn get(&mut self, id: M::Id) -> Result<Value> {
                $source::get(self, id).await
            }
            async fn get_many(&mut self, ids: &[M::Id]) -> Result<Vec<Option<Value>>> {
                $source::get_many(self, ids).await
            }
            async fn __project_many<V: FromQuery<M> + FlatProjection<M>>(
                &mut self,
                ids: &[M::Id],
            ) -> Result<Vec<Option<V>>> {
                $source::project_many(self, ids).await
            }
            async fn one(&mut self) -> Result<Value> {
                $source::one(self).await
            }
            async fn first(&mut self) -> Result<Option<Value>> {
                $source::first(self).await
            }
            async fn count(&mut self) -> Result<i64> {
                $source::count(self).await
            }
            async fn exists(&mut self) -> Result<bool> {
                $source::exists(self).await
            }
            async fn page(&mut self, number: impl Into<PageRequest> + Send) -> Result<Page<Value>> {
                $source::page(self, number).await
            }
            async fn load_page(
                &mut self,
                number: impl Into<PageRequest> + Send,
            ) -> Result<KeyedPage<M, Value>> {
                $source::load_page(self, number).await
            }
            async fn cursor_page(
                &mut self,
                key: &CursorKey,
                after: Option<&str>,
            ) -> Result<CursorPage<Value>> {
                $source::cursor_page(self, key, after).await
            }
            async fn prefetch<T: Model>(
                &mut self,
                via: Column<M, impl Relation<T> + Store + 'static>,
                parents: &[T::Id],
                size: u32,
            ) -> Result<HashMap<T::Id, Page<Value>>> {
                $source::prefetch::<T>(self, via, parents, size).await
            }
            async fn aggregate_for<T: Model, A: Measures<M>>(
                &mut self,
                via: Column<M, impl Relation<T> + Store + Send + 'static>,
                parents: &[T::Id],
                measures: A,
            ) -> Result<HashMap<T::Id, Option<A::Output>>> {
                $source::aggregate_for::<T, A>(self, via, parents, measures).await
            }
            async fn project_page<S: Selection<M>>(
                &mut self,
                columns: S,
                number: impl Into<PageRequest> + Send,
            ) -> Result<Page<S::Output>> {
                $source::project_page(self, columns, number).await
            }
            async fn __project_window<S: Selection<M>>(
                &mut self,
                columns: S,
                window: ProjectionWindow,
            ) -> Result<Page<S::Output>> {
                $source::project_window(self, columns, window).await
            }
            async fn __project_cursor<S: Selection<M>>(
                &mut self,
                columns: S,
                key: &CursorKey,
                after: Option<&str>,
            ) -> Result<CursorPage<S::Output>> {
                $source::project_cursor(self, columns, key, after).await
            }
            async fn aggregate<A: Measures<M>>(&mut self, measures: A) -> Result<A::Output> {
                $source::aggregate(self, measures).await
            }
            async fn __groups<K: Selection<M>, A: Measures<M>>(
                &mut self,
                group: Groups<M, K, (), A>,
                number: Option<PageRequest>,
            ) -> Result<Page<(K::Output, A::Output)>> {
                $source::groups(self, group, number).await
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
                number: impl Into<PageRequest> + Send,
            ) -> Result<Page<(K::Output, A::Output)>> {
                $source::grouped_page(self, keys, measures, number).await
            }
        }
    };
}
source!(Objects);
source!(ResourceQuery);

impl<M: Model, Q: ReadScope<M>> IntoFuture for ReadRange<M, Q> {
    type Output = Result<Vec<Value>>;
    type IntoFuture = Q::RangeFuture<Value>;
    fn into_future(self) -> Self::IntoFuture {
        self.0
            .query
            .collect_range(self.0.bounds.limit, self.0.bounds.offset)
    }
}

impl<M: Model, V: FromQuery<M> + FlatProjection<M>, Q: ReadScope<M>> IntoFuture
    for BoundedRows<M, Selected<M, V, Q>>
{
    type Output = Result<Vec<V>>;
    type IntoFuture = Q::RangeFuture<V>;
    fn into_future(self) -> Self::IntoFuture {
        self.query
            .source
            .collect_typed(self.bounds.limit, self.bounds.offset)
    }
}
