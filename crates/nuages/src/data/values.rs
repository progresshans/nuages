//! Owned scalar and tuple selections. The source retains its own
//! authorization and connection. A result shape never grants write access.
use super::{
    BoundedRows, Bounds, CursorKey, CursorPage, Filter, HasColumns, Model, Order, OrderTerms, Page,
    Projected, ProjectionWindow, QueryScope, QuerySet, QuerySource, Result, current::access,
    lookup,
};
use crate::db::TxMode::Snapshot;
use std::{future::IntoFuture, pin::Pin};

/// A typed, reusable selection of values. A single column returns its
/// scalar type and a tuple preserves the requested order and nullability.
/// Use [crate::ReadScope::values] on an authorized resource.
/// In storage, to-one paths use a left join. Any nullable step or nullable
/// leaf makes the result an `Option`. For a distinction between a missing
/// parent and a present parent with a null leaf, use [super::FromQuery].
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// struct Product { id: Key<Self>, name: String, price: i64 }
/// # async fn example() -> Result<()> {
/// let prices: Vec<i64> = Product::values(|p| p.price).distinct().all().await?;
/// let items = Product::filter(|p| p.price.gt(0)).values(|p| (p.id, p.name));
/// let page = items.page((1, 20)).await?;
/// let first_ten: Vec<(Key<Product>, String)> = items.limit(10).await?;
/// # Ok(())
/// # }
/// ```
///
/// A nullable relationship lifts a custom scalar once, including when
/// the column itself is optional.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(ModelField)]
/// struct Code(String);
/// #[derive(Model)]
/// #[model(name = "shop.Category", table = "category")]
/// struct Category { id: Key<Self>, code: Code, previous: Option<Code> }
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// struct Product {
///     id: Key<Self>,
///     #[column(on_delete = Restrict)] category: Option<Ref<Category>>,
/// }
/// # async fn example() -> Result<()> {
/// let codes: Vec<(Option<Code>, Option<Code>)> =
///     Product::values(|p| (p.category.code, p.category.previous)).all().await?;
/// # Ok(())
/// # }
/// ```
///
/// A collection has no implicit scalar value.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Category", table = "category", has_many(items = Product::CATEGORY))]
/// struct Category { id: Key<Self> }
/// #[derive(Model)]
/// #[model(name = "shop.Product", table = "product")]
/// struct Product {
///     id: Key<Self>, price: i64,
///     #[column(on_delete = Restrict)] category: Ref<Category>,
/// }
/// let _ = Category::values(|c| c.items.price);
/// ```
pub type ValueRows<M, S, Q = QuerySet<M>> = QuerySet<M, ValueSource<Q, S>, ValueOutput>;

#[doc(hidden)]
pub struct ValueOutput;

#[derive(Clone)]
#[doc(hidden)]
pub struct ValueSource<Q, S> {
    pub(crate) query: Q,
    pub(crate) columns: S,
    pub(crate) distinct: bool,
}

impl<M, S: Clone, Q: Clone> Clone for ValueRows<M, S, Q> {
    fn clone(&self) -> Self {
        Self::from_source(self.source.clone())
    }
}

impl<M: Model> QuerySet<M> {
    /// Select a column, a typed expression or a tuple on this query.
    /// The selector runs once at construction, without performing I/O.
    pub fn values<S: Projected<M>>(self, select: impl FnOnce(&M::Filters) -> S) -> ValueRows<M, S>
    where
        M: HasColumns,
    {
        self.values_expr(select(M::filter_columns()))
    }

    /// Select previously constructed columns or expressions. Clone the
    /// source before selecting when other reports need the original query.
    pub fn values_expr<S: Projected<M>>(self, columns: S) -> ValueRows<M, S> {
        ValueRows::from_columns(self, columns)
    }
}

impl<M, S, Q> ValueRows<M, S, Q> {
    pub(crate) fn from_columns(query: Q, columns: S) -> Self {
        Self::from_source(ValueSource {
            query,
            columns,
            distinct: false,
        })
    }

    /// Deduplicate only the selected values before paging or slicing.
    /// Explicit ordering must use columns in the selected tuple.
    pub fn distinct(mut self) -> Self {
        self.source.distinct = true;
        self
    }

    // Keyset continuation needs a stable source identity. Adding the
    // hidden tie-breaker to DISTINCT would turn duplicates into new rows.
    pub(crate) fn cursor_columns(&self) -> Result<&S> {
        if self.source.distinct {
            return Err(crate::Error::Invalid("cursor over distinct values"));
        }
        Ok(&self.source.columns)
    }

    pub fn limit(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).limit(count)
    }

    pub fn offset(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).offset(count)
    }
}

impl<M: Model, S, Q: QueryScope<M>> QuerySource<M> for ValueRows<M, S, Q> {}

impl<M: Model, S, Q: QueryScope<M>> QueryScope<M> for ValueRows<M, S, Q> {
    fn filter_expr(mut self, condition: impl Into<Filter<M>>) -> Self {
        self.source.query = self.source.query.filter_expr(condition);
        self
    }

    fn order_by_expr(mut self, order: impl OrderTerms<Order<M>>) -> Self {
        self.source.query = self.source.query.order_by_expr(order);
        self
    }

    fn clear_ordering(mut self) -> Self {
        self.source.query = self.source.query.clear_ordering();
        self
    }
}

impl<M: Model, S: Projected<M>> ValueRows<M, S> {
    async fn window(&self, window: ProjectionWindow) -> Result<Page<S::Output>> {
        self.window_for(&self.source.query, window).await
    }

    async fn window_for(
        &self,
        source: &QuerySet<M>,
        window: ProjectionWindow,
    ) -> Result<Page<S::Output>> {
        access(Snapshot, async |tx| {
            let query = tx.prepare(source)?;
            query
                .storage_values(&self.source.columns, tx)
                .window_on(&query, tx.connection_mut(), window, self.source.distinct)
                .await
        })
        .await
    }

    /// Select values for one key, or one position per supplied key. A batch
    /// preserves input order and duplicates. A missing row yields `None`,
    /// a matching row with a NULL result yields `Some(None)`. DISTINCT
    /// operates per key, so equal values at different keys keep their slots.
    pub async fn get<K: lookup::Keys<M>>(&self, keys: K) -> Result<lookup::Rows<M, K, S::Output>> {
        lookup::read!(self, keys, M, S::Output)
    }

    async fn get_one(&self, id: M::Id) -> Result<S::Output> {
        let query = self.source.query.refine(Filter::<M>::by_id(id)?);
        self.window_for(&query, ProjectionWindow::page(1, 1))
            .await?
            .exactly_one()
    }

    async fn get_many(&self, ids: &[M::Id]) -> Result<Vec<Option<S::Output>>> {
        access(Snapshot, async |tx| {
            let query = tx.prepare(&self.source.query)?;
            query
                .storage_values(&self.source.columns, tx)
                .get_many_on(
                    tx.connection_mut(),
                    ids,
                    self.source.distinct,
                    std::convert::identity,
                )
                .await
        })
        .await
    }

    /// The first result in query order. A selected NULL is Some(None).
    pub async fn first(&self) -> Result<Option<S::Output>> {
        Ok(self
            .window(ProjectionWindow::rows(Bounds::FIRST))
            .await?
            .items
            .pop())
    }

    /// Require exactly one result after any requested DISTINCT.
    pub async fn one(&self) -> Result<S::Output> {
        self.page((1, 1)).await?.exactly_one()
    }

    /// Collect all values without a page-size cap. Limit large reads.
    pub async fn all(&self) -> Result<Vec<S::Output>> {
        Ok(self
            .window(ProjectionWindow::rows(Bounds::default()))
            .await?
            .items)
    }

    pub async fn page(&self, (number, size): (u32, u32)) -> Result<Page<S::Output>> {
        self.window(ProjectionWindow::page(number, size)).await
    }

    /// Continue a non-distinct selection in source order. The result retains
    /// only the requested columns, even when the cursor needs other keys.
    pub async fn cursor_page(
        &self,
        key: &CursorKey,
        (after, size): (Option<&str>, u32),
    ) -> Result<CursorPage<S::Output>> {
        let columns = self.cursor_columns()?;
        access(Snapshot, async |tx| {
            self.source
                .query
                .storage_values(columns, tx)
                .cursor_page(tx, key, after, size)
                .await
        })
        .await
    }

    async fn cardinality(&self, probe: bool) -> Result<i64> {
        access(Snapshot, async |tx| {
            let query = tx.prepare(&self.source.query)?;
            query
                .storage_values(&self.source.columns, tx)
                .cardinality_on(tx.connection_mut(), self.source.distinct, probe)
                .await
        })
        .await
    }

    /// Count result rows, including a NULL tuple once under DISTINCT.
    pub async fn count(&self) -> Result<i64> {
        self.cardinality(false).await
    }

    pub async fn exists(&self) -> Result<bool> {
        Ok(self.cardinality(true).await? != 0)
    }
}

impl<M: Model, S: Projected<M>> BoundedRows<M, ValueRows<M, S>> {
    pub async fn all(&self) -> Result<Vec<S::Output>> {
        Ok(self
            .query
            .window(ProjectionWindow::rows(self.bounds))
            .await?
            .items)
    }
}

impl<M: Model, S: Projected<M> + 'static> IntoFuture for BoundedRows<M, ValueRows<M, S>> {
    type Output = Result<Vec<S::Output>>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { self.all().await })
    }
}
