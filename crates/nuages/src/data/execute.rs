//! Model terminals compose the same QuerySet used by explicit transactions.
//! A reusable query never stores the selected app, identity or a database row.
use super::lookup::{self, Project, Shape};
use super::{
    Assignment, BoundedRows, Bounds, CursorKey, CursorPage, Filter, FlatProjection, FromQuery,
    Measures, Model, Order, OrderTerms, Page, ProjectionWindow, QueryScope, QuerySet, QuerySource,
    Result, Revision, current::access,
};
use crate::db::TxMode::{Snapshot, Write};
use std::marker::PhantomData;

impl<M: Model> QuerySet<M> {
    /// Read one row by primary key or look up an ordered list of keys.
    /// A missing or filtered single key returns [crate::Error::NotFound].
    /// Lists preserve the order and duplicates, returning `None` for gaps.
    ///
    /// ```no_run
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name="shop.Item", table="item")]
    /// struct Item { id: Key<Self>, active: bool }
    /// async fn find(id: Key<Item>) -> Result<()> {
    ///     let item = Item::get(id).await?;
    ///     let entries = Item::filter(|i| i.active).get([id, id]).await?;
    ///     let _: (Item, Vec<Option<Item>>) = (item, entries);
    ///     Ok(())
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// use nuages::prelude::*;
    /// #[derive(Model)]
    /// #[model(name="shop.Item", table="item")]
    /// struct Item { id: Key<Self> }
    /// #[derive(Model)]
    /// #[model(name="shop.Order", table="orders")]
    /// struct Order { id: Key<Self> }
    /// async fn invalid(id: Key<Order>) { let _ = Item::get([id]).await; }
    /// ```
    pub async fn get<K: lookup::Keys<M>>(&self, keys: K) -> Result<lookup::Rows<M, K, M>> {
        K::Shape::read(keys.input(), self, Self::get_one, Self::get_many).await
    }

    async fn get_one(&self, id: M::Id) -> Result<M> {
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

    /// Read (page number, size), preserving the order and filters.
    pub async fn page(&self, (number, size): (u32, u32)) -> Result<Page<M>> {
        access(Snapshot, async |tx| tx.page(self, number, size).await).await
    }

    /// Continue in this query's stable order from a signed position.
    pub async fn cursor_page(
        &self,
        key: &CursorKey,
        (after, size): (Option<&str>, u32),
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

    crate::data::aggregate_selector!(pub for M);

    /// Execute a previously constructed reduction with this query's scope.
    pub async fn aggregate_expr<A: Measures<M>>(&self, values: A) -> Result<A::Output> {
        access(Snapshot, async move |tx| tx.aggregate(self, values).await).await
    }

    /// Keep this query's predicates and ordering when choosing a named result.
    pub fn select<V: FromQuery<M>>(self) -> Selected<M, V> {
        Selected::from_source(self)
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
pub type Selected<M, V, Q = QuerySet<M>> = QuerySet<M, Q, ViewOutput<V>>;

#[doc(hidden)]
pub struct ViewOutput<V>(PhantomData<fn() -> V>);

impl<M, V, Q: Clone> Clone for Selected<M, V, Q> {
    fn clone(&self) -> Self {
        Self::from_source(self.source.clone())
    }
}

impl<M, V, Q> Selected<M, V, Q> {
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
        Self::from_source(self.source.filter_expr(condition))
    }
    fn order_by_expr(self, order: impl OrderTerms<Order<M>>) -> Self {
        Self::from_source(self.source.order_by_expr(order))
    }
    fn clear_ordering(self) -> Self {
        Self::from_source(self.source.clear_ordering())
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
            super::current::selection::<M, V>(
                &self.source,
                tx,
                ProjectionWindow::rows(bounds),
                false,
            )
            .await
        })
        .await?;
        Ok(result.items)
    }

    /// Count matching parents without fetching their related rows. Every
    /// declared input must be accessible on this transaction.
    pub async fn count(&self) -> Result<i64> {
        access(Snapshot, async |tx| {
            V::__validate(&self.source, tx)?;
            tx.count(&self.source).await
        })
        .await
    }

    /// Probe for one matching parent under the same projection checks.
    pub async fn exists(&self) -> Result<bool> {
        access(Snapshot, async |tx| {
            V::__validate(&self.source, tx)?;
            tx.exists(&self.source).await
        })
        .await
    }

    /// Collect every match on a storage-only model. Limit large selections.
    pub async fn all(&self) -> Result<Vec<V>> {
        self.rows(Bounds::default()).await
    }

    /// Read (page number, size), preserving the order and filters.
    pub async fn page(&self, (number, size): (u32, u32)) -> Result<Page<V>> {
        access(Snapshot, async |tx| {
            super::current::selection::<M, V>(
                &self.source,
                tx,
                ProjectionWindow::page(number, size),
                false,
            )
            .await
        })
        .await
    }

    /// A cursor over scalar columns, including any extra ordering keys
    /// in the SQL selection only, never in the result type.
    pub async fn cursor_page(
        &self,
        key: &CursorKey,
        (after, size): (Option<&str>, u32),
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

    /// Narrow a parent by key before reading related rows. On scalar views
    /// a list returns one position per input, even when the view omits its key.
    pub async fn get<K: lookup::Keys<M>>(&self, keys: K) -> Result<lookup::Rows<M, K, V>>
    where
        K::Shape: lookup::Project<M, V>,
    {
        K::Shape::project(keys.input(), self).await
    }

    pub(super) async fn get_one(&self, id: M::Id) -> Result<V> {
        let query = self.source.refine(Filter::<M>::by_id(id)?);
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
        Ok(self.rows(Bounds::FIRST).await?.pop())
    }

    /// Require one parent. Detect a duplicate before loading collections.
    pub async fn one(&self) -> Result<V> {
        single(&self.source).await
    }
}

async fn single<M: Model, V: FromQuery<M>>(query: &QuerySet<M>) -> Result<V> {
    let page = access(Snapshot, async |tx| {
        super::current::selection::<M, V>(query, tx, ProjectionWindow::page(1, 1), true).await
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
