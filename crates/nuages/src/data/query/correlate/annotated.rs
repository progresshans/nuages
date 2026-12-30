use super::*;
use crate::data::{
    BoundedRows, Bounds, Filter, HasColumns, Order, OrderTerms, QueryScope, QuerySet, QuerySource,
    current::access,
};
use crate::db::TxMode::Snapshot;

/// A reusable storage query yielding each parent with its own annotations.
/// The caller's filters, order and scope belong to the parent query.
pub type Annotated<M, A> = QuerySet<M, AnnotationSource<M, A>, AnnotationOutput>;

#[doc(hidden)]
pub struct AnnotationOutput;

#[doc(hidden)]
pub struct AnnotationSource<M, A> {
    query: QuerySet<M>,
    annotations: A,
}

impl<M: Model, A: Annotations<M> + Clone> Clone for Annotated<M, A> {
    fn clone(&self) -> Self {
        self.source
            .query
            .clone()
            .annotate_expr(self.source.annotations.clone())
    }
}

impl<M: Model, A: Annotations<M>> QuerySource<M> for Annotated<M, A> {}

impl<M: Model, A: Annotations<M>> QueryScope<M> for Annotated<M, A> {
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
        Annotated::from_source(AnnotationSource {
            query: self,
            annotations,
        })
    }
}

impl<M: Model, A: Annotations<M>> Annotated<M, A> {
    /// Set the total number of parents, keeping every matching related
    /// row of each parent in its respective aggregate.
    pub fn limit(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).limit(count)
    }

    pub fn offset(self, count: u32) -> BoundedRows<M, Self> {
        BoundedRows::new(self).offset(count)
    }

    fn decode(&self, row: &Row, aliases: &[String]) -> Result<(M, A::Output)> {
        Ok((
            M::decode(row)?,
            self.source.annotations.decode(row, &mut aliases.iter())?,
        ))
    }

    async fn read(
        &self,
        parent: &QuerySet<M>,
        span: ProjectionSpan,
    ) -> Result<Page<(M, A::Output)>> {
        access(Snapshot, async |tx| {
            let plan = AnnotationPlan::compile(tx, parent, &self.source.annotations, None, span)?;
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

    async fn rows(&self, bounds: Bounds) -> Result<Vec<(M, A::Output)>> {
        Ok(self
            .read(&self.source.query, ProjectionSpan::Rows(bounds))
            .await?
            .items)
    }

    /// Read all matching parents in their original order.
    pub async fn all(&self) -> Result<Vec<(M, A::Output)>> {
        self.rows(Bounds::default()).await
    }

    /// Page the parents, including a single lookahead row.
    pub async fn page(&self, (number, size): (u32, u32)) -> Result<Page<(M, A::Output)>> {
        self.read(&self.source.query, ProjectionSpan::Page(number, size))
            .await
    }

    /// Read only the first matching parent and its annotations.
    pub async fn first(&self) -> Result<Option<(M, A::Output)>> {
        Ok(self.rows(Bounds::FIRST).await?.pop())
    }

    /// Narrow this branch by primary key before computing the annotations.
    pub async fn get(&self, id: M::Id) -> Result<(M, A::Output)> {
        let parent = self.source.query.refine(Filter::<M>::by_id(id)?);
        self.read(&parent, ProjectionSpan::Rows(Bounds::FIRST))
            .await?
            .exactly_one()
    }

    /// Require exactly one parent, fetching at most one additional match.
    pub async fn one(&self) -> Result<(M, A::Output)> {
        self.page((1, 1)).await?.exactly_one()
    }

    // Compile the same columns, aliases, scopes and expressions as all().
    // Only the parent query is dispatched for a cardinality check.
    fn validate(&self, tx: &mut Transaction) -> Result<()> {
        AnnotationPlan::compile(
            tx,
            &self.source.query,
            &self.source.annotations,
            None,
            ProjectionSpan::Rows(Bounds::default()),
        )
        .map(drop)
    }

    /// Count matching parents without executing any annotation.
    pub async fn count(&self) -> Result<i64> {
        access(Snapshot, async |tx| {
            self.validate(tx)?;
            tx.count(&self.source.query).await
        })
        .await
    }

    /// Probe for a parent after checking access to every annotation.
    pub async fn exists(&self) -> Result<bool> {
        access(Snapshot, async |tx| {
            self.validate(tx)?;
            tx.exists(&self.source.query).await
        })
        .await
    }
}

impl<M: Model, A: Annotations<M>> BoundedRows<M, Annotated<M, A>> {
    pub async fn all(&self) -> Result<Vec<(M, A::Output)>> {
        self.query.rows(self.bounds).await
    }
}

impl<M: Model, A: Annotations<M> + 'static> IntoFuture for BoundedRows<M, Annotated<M, A>> {
    type Output = Result<Vec<(M, A::Output)>>;
    type IntoFuture = std::pin::Pin<Box<dyn Future<Output = Self::Output> + Send>>;
    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { self.all().await })
    }
}
