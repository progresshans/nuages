use super::{
    metrics::{Controls, Purpose},
    *,
};
use crate::data::{
    BoundedRows, Bounds, Filter, HasColumns, Order, OrderTerms, QueryScope, QuerySet, QuerySource,
    current::access, keyed_rows, lookup,
};
use crate::db::TxMode::Snapshot;

/// A reusable storage query yielding each parent with its own annotations.
/// The caller's filters, order and scope belong to the parent query.
pub type Annotated<M, A, R = Pairs> = QuerySet<M, AnnotationSource<M, A>, AnnotationOutput<R>>;

#[doc(hidden)]
pub struct AnnotationOutput<R>(Marker<R>);

#[doc(hidden)]
pub struct AnnotationSource<M, A> {
    query: QuerySet<M>,
    annotations: A,
    controls: Controls<M>,
}

#[doc(hidden)]
pub trait Layout<M: Model, A: Annotations<M>> {
    type Item: Send;
    const PROJECT: bool;
    fn validate() -> Result<()> {
        Ok(())
    }
    fn decode(model: M, metrics: &A, row: &Row, aliases: &[String]) -> Result<Self::Item>;
}

#[doc(hidden)]
pub struct Pairs;
impl<M: Model, A: Annotations<M>> Layout<M, A> for Pairs {
    type Item = (M, A::Output);
    const PROJECT: bool = true;
    fn decode(model: M, metrics: &A, row: &Row, aliases: &[String]) -> Result<Self::Item> {
        Ok((model, metrics.decode(row, &mut aliases.iter())?))
    }
}

#[doc(hidden)]
pub struct Parents;
impl<M: Model, A: Annotations<M>> Layout<M, A> for Parents {
    type Item = M;
    const PROJECT: bool = false;
    fn decode(model: M, _: &A, _: &Row, _: &[String]) -> Result<M> {
        Ok(model)
    }
}

impl<M: Model, A: Annotations<M> + Clone, R> Clone for Annotated<M, A, R> {
    fn clone(&self) -> Self {
        Self::from_source(AnnotationSource {
            query: self.source.query.clone(),
            annotations: self.source.annotations.clone(),
            controls: self.source.controls.clone(),
        })
    }
}

impl<M: Model, A: Annotations<M>, R> QuerySource<M> for Annotated<M, A, R> {}

impl<M: Model, A: Annotations<M>, R> QueryScope<M> for Annotated<M, A, R> {
    fn filter_expr(mut self, condition: impl Into<Filter<M>>) -> Self {
        self.source.query = self.source.query.filter_expr(condition);
        self
    }
    fn order_by_expr(mut self, order: impl OrderTerms<Order<M>>) -> Self {
        self.source.controls.clear_order();
        self.source.query = self.source.query.order_by_expr(order);
        self
    }
    fn clear_ordering(mut self) -> Self {
        self.source.controls.clear_order();
        self.source.query = self.source.query.clear_ordering();
        self
    }
}

impl<M: Model> QuerySet<M> {
    /// Compute independent related values in the parent SELECT, without
    /// multiplying rows across collections. The selector runs once.
    pub fn annotate<A: Annotations<M>>(
        self,
        select: impl FnOnce(&M::Filters) -> A,
    ) -> Annotated<M, A>
    where
        M: HasColumns,
    {
        self.annotate_expr(select(M::filter_columns()))
    }

    /// Attach a previously built annotation or tuple of annotations.
    pub fn annotate_expr<A: Annotations<M>>(self, annotations: A) -> Annotated<M, A> {
        Annotated::build(self, annotations)
    }

    /// Filter or sort by calculated values, returning only the parent model.
    pub fn alias_expr<A: Annotations<M>>(self, annotations: A) -> Annotated<M, A, Parents> {
        Annotated::build(self, annotations)
    }
}

impl<M: Model, A: Annotations<M>, R: Layout<M, A>> Annotated<M, A, R> {
    pub(super) fn build(query: QuerySet<M>, annotations: A) -> Self {
        Self::from_source(AnnotationSource {
            query,
            annotations,
            controls: Controls::default(),
        })
    }

    /// Filter the calculated values without changing the source of a
    /// reduction. The selector receives handles in the tuple's exact shape.
    #[must_use]
    pub fn filter_metric(mut self, select: impl FnOnce(A::Keys<A>) -> MetricFilter<A>) -> Self {
        self.source
            .controls
            .filter(select(A::keys::<A>(&mut MetricSlots(0))));
        self
    }

    pub(super) fn add_filter<D>(mut self, term: MetricFilter<D>) -> Self {
        self.source.controls.filter(term);
        self
    }

    /// Replace ordering with measures and optional parent tie-breakers.
    /// Reuse the same SQL alias across filtering, ordering and selection.
    #[must_use]
    pub fn order_by_metric<K: OrderTerms<MetricOrder<M, A>>>(
        self,
        select: impl FnOnce(A::Keys<A>) -> K,
    ) -> Self {
        self.sort_metrics(select(A::keys::<A>(&mut MetricSlots(0))))
    }

    pub(super) fn sort_metrics<D>(mut self, keys: impl OrderTerms<MetricOrder<M, D>>) -> Self {
        self.source.query = self.source.query.clear_ordering();
        self.source.controls.order(keys);
        self
    }

    /// Set the total number of parents, keeping every matching related
    /// row of each parent in its respective aggregate.
    pub fn limit(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).limit(count)
    }

    pub fn offset(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).offset(count)
    }

    fn decode(&self, row: &Row, aliases: &[String]) -> Result<R::Item> {
        R::decode(M::decode(row)?, &self.source.annotations, row, aliases)
    }

    fn plan(
        &self,
        tx: &mut Transaction,
        source: &QuerySet<M>,
        purpose: Purpose,
    ) -> Result<AnnotationPlan> {
        R::validate()?;
        AnnotationPlan::measured(
            tx,
            source,
            &self.source.annotations,
            &self.source.controls,
            R::PROJECT,
            purpose,
        )
    }

    async fn read(&self, parent: &QuerySet<M>, span: ProjectionSpan) -> Result<Page<R::Item>> {
        access(Snapshot, async |tx| {
            let plan = self.plan(tx, parent, Purpose::Rows(span))?;
            match span {
                ProjectionSpan::Rows(_) => plan
                    .sql
                    .collect_rows(tx.connection_mut(), |row| {
                        self.decode(&Row(row), &plan.aliases)
                    })
                    .await
                    .map(Page::exact_range),
                ProjectionSpan::Page(number, size) => {
                    let rows = plan.sql.fetch_all(tx.connection_mut()).await?;
                    decode_page(rows, number, size, |row| self.decode(row, &plan.aliases))
                }
            }
        })
        .await
    }

    async fn rows(&self, bounds: Bounds) -> Result<Vec<R::Item>> {
        Ok(self
            .read(&self.source.query, ProjectionSpan::Rows(bounds))
            .await?
            .items)
    }

    /// Read all matching parents in their effective order.
    pub async fn all(&self) -> Result<Vec<R::Item>> {
        self.rows(Bounds::default()).await
    }

    /// Page the parents, including a single lookahead row.
    pub async fn page(&self, (number, size): (u32, u32)) -> Result<Page<R::Item>> {
        self.read(&self.source.query, ProjectionSpan::Page(number, size))
            .await
    }

    /// Read only the first matching parent and its selected annotations.
    pub async fn first(&self) -> Result<Option<R::Item>> {
        Ok(self.rows(Bounds::FIRST).await?.pop())
    }

    /// Restrict the parents by key before computing their annotations.
    /// A batch preserves the input order, repetitions and missing slots.
    pub async fn get<K: lookup::Keys<M>>(&self, keys: K) -> Result<lookup::Rows<M, K, R::Item>> {
        lookup::read!(self, keys, M, R::Item)
    }

    async fn get_one(&self, id: M::Id) -> Result<R::Item> {
        let parent = self.source.query.refine(Filter::<M>::by_id(id)?);
        access(Snapshot, async |tx| {
            let plan = self.plan(tx, &parent, Purpose::Keys)?;
            let row = plan.sql.fetch_one(tx.connection_mut()).await?;
            self.decode(&Row(row), &plan.aliases)
        })
        .await
    }

    /// Read each distinct parent once in a single snapshot. Repeated
    /// positions receive independent results without requiring Clone.
    pub async fn get_many(&self, ids: &[M::Id]) -> Result<Vec<Option<R::Item>>> {
        access(Snapshot, async |tx| {
            let parent = &self.source.query;
            // Validate even an empty request. The complete plan reserves
            // parameters for child scopes and reduction filters as well
            // as the parent predicates before sizing the key batches.
            let reserved = self.plan(tx, parent, Purpose::Keys)?.sql.bind_count();
            let width = relations::batch_width(tx.connection_mut().dialect(), reserved)?;
            let id = M::field("id")?;
            let column = Column::<M, M::Id>::__new(id);
            let (keys, mut results) = keyed_rows(ids);
            for batch in keys.chunks(width) {
                let selected = parent.refine(column.is_in(batch.iter().copied()));
                let plan = self.plan(tx, &selected, Purpose::Keys)?;
                plan.sql
                    .collect_rows(tx.connection_mut(), |raw| {
                        let row = Row(raw);
                        let key = M::Id::read(&row, id.column)?;
                        results.insert(key, self.decode(&row, &plan.aliases)?, |_| {
                            self.decode(&row, &plan.aliases)
                        })
                    })
                    .await?;
            }
            Ok(results.items)
        })
        .await
    }

    /// Require exactly one parent, fetching at most one additional match.
    pub async fn one(&self) -> Result<R::Item> {
        self.page((1, 1)).await?.exactly_one()
    }

    /// Count matching parents. Only filtered metrics run on the server.
    pub async fn count(&self) -> Result<i64> {
        access(Snapshot, async |tx| {
            let plan = self.plan(tx, &self.source.query, Purpose::Count)?;
            Ok(plan
                .sql
                .scalar::<i64>()
                .fetch_one(tx.connection_mut())
                .await?)
        })
        .await
    }

    /// Probe for a parent after checking access to every annotation.
    pub async fn exists(&self) -> Result<bool> {
        access(Snapshot, async |tx| {
            let plan = self.plan(tx, &self.source.query, Purpose::Exists)?;
            Ok(plan
                .sql
                .fetch_optional(tx.connection_mut())
                .await?
                .is_some())
        })
        .await
    }
}

impl<M: Model, A: Annotations<M>, R: Layout<M, A>> BoundedRows<M, Annotated<M, A, R>> {
    pub async fn all(&self) -> Result<Vec<R::Item>> {
        self.query.rows(self.bounds).await
    }
}

impl<M: Model, A: Annotations<M> + 'static, R: Layout<M, A> + 'static> IntoFuture
    for BoundedRows<M, Annotated<M, A, R>>
{
    type Output = Result<Vec<R::Item>>;
    type IntoFuture = std::pin::Pin<Box<dyn Future<Output = Self::Output> + Send>>;
    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { self.all().await })
    }
}
