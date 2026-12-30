//! Model terminals compose the same Query used by explicit transactions.
//! A reusable query never stores the selected app, identity or a database row.
use super::{
    Assignment, BoundedRows, Bounds, Column, CursorKey, CursorPage, Filter, FlatProjection,
    FromQuery, HasColumns, Measures, Model, Order, OrderTerms, Page, Projected, ProjectionWindow,
    Query, QueryScope, QuerySource, Result, Revision, current::access,
};
use crate::db::TxMode::{Snapshot, Write};
use std::marker::PhantomData;

impl<M: Model> Query<M> {
    /// Read by primary key without discarding any filters.
    pub async fn get(&self, id: M::Id) -> Result<M> {
        access(Snapshot, async |tx| tx.get(self, id).await).await
    }

    /// Read each distinct key once, using the current transaction or opening
    /// one snapshot for all batches.
    /// Results follow the input keys regardless of ordering. Missing or filtered
    /// keys yield `None`, and duplicate keys receive separate owned rows.
    pub async fn get_many(&self, ids: &[M::Id]) -> Result<Vec<Option<M>>> {
        access(Snapshot, async |tx| tx.get_many(self, ids).await).await
    }

    /// Fail on both an empty result and multiple matching rows.
    pub async fn one(&self) -> Result<M> {
        access(Snapshot, async |tx| tx.one(self).await).await
    }

    pub async fn first(&self) -> Result<Option<M>> {
        access(Snapshot, async |tx| tx.first(self).await).await
    }

    pub async fn all(&self) -> Result<Vec<M>> {
        access(Snapshot, async |tx| tx.all(self).await).await
    }

    pub async fn page(&self, number: u32, size: u32) -> Result<Page<M>> {
        access(Snapshot, async |tx| tx.page(self, number, size).await).await
    }

    /// Continue in this query's stable order from a signed position.
    pub async fn cursor_page(
        &self,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<CursorPage<M>> {
        access(Snapshot, async |tx| {
            tx.cursor_page(self, key, after, size).await
        })
        .await
    }

    pub async fn count(&self) -> Result<i64> {
        access(Snapshot, async |tx| tx.count(self).await).await
    }

    pub async fn exists(&self) -> Result<bool> {
        access(Snapshot, async |tx| tx.exists(self).await).await
    }

    pub async fn keys(&self) -> Result<Vec<M::Id>> {
        access(Snapshot, async |tx| tx.keys(self).await).await
    }

    pub async fn aggregate<A: Measures<M>>(&self, values: A) -> Result<A::Output> {
        access(Snapshot, async move |tx| tx.aggregate(self, values).await).await
    }

    /// Choose measures once from this model's columns. Per-measure filters
    /// apply within the source's existing predicates and organization.
    pub fn aggregate_with<A: Measures<M>>(
        &self,
        select: impl FnOnce(&M::Columns) -> A,
    ) -> impl Future<Output = Result<A::Output>> + Send
    where
        M: HasColumns,
    {
        self.aggregate(select(M::cols()))
    }

    /// Read a page of typed columns or expressions on the current connection.
    /// For an explicit transaction use [Self::project] and its page method.
    pub async fn project_page<S: Projected<M>>(
        &self,
        columns: S,
        number: u32,
        size: u32,
    ) -> Result<Page<S::Output>> {
        access(Snapshot, async move |tx| {
            self.project(columns).page(tx, number, size).await
        })
        .await
    }

    /// Choose this page's columns once, keeping the query's current order.
    pub fn project_page_with<S: Projected<M>>(
        &self,
        number: u32,
        size: u32,
        select: impl FnOnce(&M::Columns) -> S,
    ) -> impl Future<Output = Result<Page<S::Output>>> + Send
    where
        M: HasColumns,
    {
        self.project_page(select(M::cols()), number, size)
    }

    /// Read all groups in key order. Use [Self::group_by] for HAVING,
    /// custom group ordering or per-partition limits.
    pub async fn grouped<K: Projected<M>, A: Measures<M>>(
        &self,
        keys: K,
        measures: A,
    ) -> Result<Vec<(K::Output, A::Output)>> {
        self.group_by(keys).annotate(measures).all().await
    }

    /// Choose the grouping keys and measures in one selector.
    pub fn grouped_with<K: Projected<M>, A: Measures<M>>(
        &self,
        select: impl FnOnce(&M::Columns) -> (K, A),
    ) -> impl Future<Output = Result<Vec<(K::Output, A::Output)>>> + Send
    where
        M: HasColumns,
    {
        let (keys, measures) = select(M::cols());
        self.grouped(keys, measures)
    }

    /// Page the reduced groups, including one lookahead group.
    pub async fn grouped_page<K: Projected<M>, A: Measures<M>>(
        &self,
        keys: K,
        measures: A,
        number: u32,
        size: u32,
    ) -> Result<Page<(K::Output, A::Output)>> {
        self.group_by(keys)
            .annotate(measures)
            .page(number, size)
            .await
    }

    /// Choose grouping keys and measures for a page on the active transaction.
    pub fn grouped_page_with<K: Projected<M>, A: Measures<M>>(
        &self,
        number: u32,
        size: u32,
        select: impl FnOnce(&M::Columns) -> (K, A),
    ) -> impl Future<Output = Result<Page<(K::Output, A::Output)>>> + Send
    where
        M: HasColumns,
    {
        let (keys, measures) = select(M::cols());
        self.grouped_page(keys, measures, number, size)
    }

    /// Keep this query's predicates and ordering when choosing a named result.
    pub fn select<V: FromQuery<M>>(self) -> Selected<M, V> {
        Selected::new(self)
    }

    /// Change one matching row. Pass its revision on versioned models.
    pub async fn update(
        &self,
        id: M::Id,
        expected: Option<Revision>,
        values: impl Into<Vec<Assignment<M>>>,
    ) -> Result<M> {
        let values = values.into();
        access(Write, async move |tx| {
            tx.update(self, id, expected, values).await
        })
        .await
    }

    /// Remove one matching row. The same scope and revision checks apply.
    pub async fn delete(&self, id: M::Id, expected: Option<Revision>) -> Result<()> {
        access(Write, async |tx| tx.delete(self, id, expected).await).await
    }
}

impl<M: Model> BoundedRows<M> {
    /// Fetch exactly the selected range, without page lookahead.
    pub async fn all(&self) -> Result<Vec<M>> {
        access(Snapshot, async |tx| tx.all(self).await).await
    }
}

/// A named result over a storage query or an already authorized [crate::ReadScope].
/// Both share query composition, including custom methods. The original source
/// determines which reads are permitted and which connection they use.
pub type Selected<M, V, Q = Query<M>> = super::QuerySet<M, Q, ViewOutput<V>>;

#[doc(hidden)]
pub struct ViewOutput<V>(PhantomData<fn() -> V>);

impl<M, V, Q: Clone> Clone for Selected<M, V, Q> {
    fn clone(&self) -> Self {
        Self::new(self.source.clone())
    }
}

impl<M, V, Q> Selected<M, V, Q> {
    pub(crate) fn new(query: Q) -> Self {
        Self::from_source(query)
    }

    /// Cap the ordered rows before decoding or prefetching. Mounted
    /// resources reject limits larger than their configured page size.
    pub fn limit(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).limit(count)
    }

    /// Skip ordered parents, retaining the selection. Resources also
    /// require an explicit limit before collecting the range.
    pub fn offset(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).offset(count)
    }
}

impl<M: Model, V, Q: QueryScope<M>> QuerySource<M> for Selected<M, V, Q> {}

impl<M: Model, V, Q: QueryScope<M>> QueryScope<M> for Selected<M, V, Q> {
    fn filter_expr(self, condition: impl Into<Filter<M>>) -> Self {
        Self::new(self.source.filter_expr(condition))
    }
    fn order_by(self, order: impl OrderTerms<Order<M>>) -> Self {
        Self::new(self.source.order_by(order))
    }
    fn then_by(self, order: impl OrderTerms<Order<M>>) -> Self {
        Self::new(self.source.then_by(order))
    }
    fn clear_ordering(self) -> Self {
        Self::new(self.source.clear_ordering())
    }
}

impl<M: Model, V: FromQuery<M>> BoundedRows<M, Selected<M, V>> {
    /// Fetch the requested parent range with no extra lookahead row.
    pub async fn all(&self) -> Result<Vec<V>> {
        self.query.rows(self.bounds).await
    }
}

impl<M: Model, V: FromQuery<M>> Selected<M, V> {
    /// Add a typed predicate on a reusable branch without cloning any rows.
    pub fn refine(&self, condition: impl Into<Filter<M>>) -> Self {
        self.source.refine(condition.into()).select()
    }

    async fn rows(&self, bounds: Bounds) -> Result<Vec<V>> {
        let result = access(Snapshot, async |tx| {
            V::__page(&self.source, tx, ProjectionWindow::rows(bounds), false).await
        })
        .await?;
        Ok(result.items)
    }

    /// Collect every match on a storage-only model. Limit large selections.
    pub async fn all(&self) -> Result<Vec<V>> {
        self.rows(Bounds::default()).await
    }

    pub async fn page(&self, number: u32, size: u32) -> Result<Page<V>> {
        access(Snapshot, async |tx| {
            self.source.page_as::<V>(tx, number, size).await
        })
        .await
    }

    /// A cursor over scalar columns, including any extra ordering keys
    /// in the SQL selection only, never in the result type.
    pub async fn cursor_page(
        &self,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<CursorPage<V>>
    where
        V: FlatProjection<M>,
    {
        access(Snapshot, async |tx| {
            let fields = V::__fields();
            let page = self
                .source
                .project(fields.columns)
                .cursor_page(tx, key, after, size)
                .await?;
            Ok(page.map(fields.build))
        })
        .await
    }

    /// An exact primary key narrows the parent before related rows are read.
    pub async fn get(&self, id: M::Id) -> Result<V> {
        let id_column = Column::<M, M::Id>::__new(M::field("id")?);
        let query = self.source.refine(id_column.eq(id));
        single(&query).await
    }

    /// Read a scalar projection for each key, preserving duplicates and gaps.
    /// The projection may omit the key. Use [Self::page] for related results.
    pub async fn get_many(&self, ids: &[M::Id]) -> Result<Vec<Option<V>>>
    where
        V: FlatProjection<M>,
    {
        access(Snapshot, async |tx| {
            let query = tx.prepare(&self.source)?;
            let fields = V::__fields();
            query
                .project(fields.columns)
                .get_many_on(tx.connection_mut(), ids, fields.build)
                .await
        })
        .await
    }

    pub async fn first(&self) -> Result<Option<V>> {
        Ok(self
            .rows(Bounds {
                limit: Some(1),
                offset: None,
            })
            .await?
            .pop())
    }

    /// Require one parent. Detect a duplicate before loading collections.
    pub async fn one(&self) -> Result<V> {
        single(&self.source).await
    }
}

async fn single<M: Model, V: FromQuery<M>>(query: &Query<M>) -> Result<V> {
    let page = access(Snapshot, async |tx| {
        V::__page(query, tx, ProjectionWindow::page(1, 1), true).await
    })
    .await?;
    page.exactly_one()
}

/// Executing a bounded plan consumes the plan. Use `all()` to borrow it again.
impl<M: Model> IntoFuture for BoundedRows<M> {
    type Output = Result<Vec<M>>;
    type IntoFuture = std::pin::Pin<Box<dyn Future<Output = Self::Output> + Send>>;
    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { self.all().await })
    }
}

impl<M: Model, V: FromQuery<M>> IntoFuture for BoundedRows<M, Selected<M, V>> {
    type Output = Result<Vec<V>>;
    type IntoFuture = std::pin::Pin<Box<dyn Future<Output = Self::Output> + Send>>;
    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { self.all().await })
    }
}
