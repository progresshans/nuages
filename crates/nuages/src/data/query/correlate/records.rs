//! The derive describes a row and a set of typed handles. Storage, SQL
//! authorization, aggregation and pagination use the ordinary annotated plan.
use super::{annotated::Layout, *};
use crate::data::{Filter, HasColumns, OrderTerms, QueryScope};

/// A named model with independent, typed annotations. Derive with
/// `#[derive(Annotations)]`, one `#[source]` field containing the model,
/// and one or more relationship measures.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name="blog.Post",table="post",has_many(replies=Reply::POST))]
/// struct Post { id:Key<Self>, title:String }
/// #[derive(Model)]
/// #[model(name="blog.Reply",table="reply")]
/// struct Reply { id:Key<Self>, #[column(on_delete=Restrict)] post:Ref<Post> }
/// #[derive(Annotations)]
/// struct Discussion {
///     #[source] post: Post,
///     #[count(replies)] reply_count:i64,
/// }
/// # async fn read() -> Result<()> {
/// let rows = Post::annotate_as::<Discussion>()
///     .filter(|p| p.reply_count.gte(1))
///     .order_by(|p| (p.reply_count, p.title.asc()))
///     .limit(20).await?;
/// for row in rows { println!("{} {}", row.title, row.reply_count); }
/// # Ok(()) }
/// ```
pub trait AnnotationRecord<M: HasColumns>: Sized + Send + 'static {
    #[doc(hidden)]
    type Values: Send;
    #[doc(hidden)]
    type Keys;
    #[doc(hidden)]
    type Columns;
    #[doc(hidden)]
    const LABELS: &'static [&'static str];
    #[doc(hidden)]
    fn measures() -> impl RecordMetrics<M, Self>;
    #[doc(hidden)]
    fn columns(keys: Self::Keys) -> Self::Columns;
    #[doc(hidden)]
    fn assemble(model: M, values: Self::Values) -> Self;
}

#[doc(hidden)]
pub trait RecordMetrics<M: HasColumns, S: AnnotationRecord<M>>:
    Annotations<M, Output = S::Values, Keys<S> = S::Keys> + Clone + 'static
{
}
impl<M: HasColumns, S: AnnotationRecord<M>, A> RecordMetrics<M, S> for A where
    A: Annotations<M, Output = S::Values, Keys<S> = S::Keys> + Clone + 'static
{
}

#[doc(hidden)]
pub struct NamedAnnotation<S, const PROJECT: bool>(Marker<S>);

fn validate<M: HasColumns, S: AnnotationRecord<M>>() -> Result<()> {
    // A named row exposes the entire parent via Deref. It cannot be used
    // to bypass a partial schema, even by filtering on its alias only.
    for field in M::FIELDS {
        super::super::change::readable::<M>(field)?;
        if S::LABELS.iter().any(|label| {
            label.eq_ignore_ascii_case(field.name) || label.eq_ignore_ascii_case(field.column)
        }) {
            return Err(Error::Invalid("annotation shadows a parent field"));
        }
    }
    Ok(())
}

impl<M: HasColumns, S: AnnotationRecord<M>, A: RecordMetrics<M, S>> Layout<M, A>
    for NamedAnnotation<S, true>
{
    type Item = S;
    const PROJECT: bool = true;
    fn validate() -> Result<()> {
        validate::<M, S>()
    }
    fn decode(model: M, metrics: &A, row: &Row, aliases: &[String]) -> Result<S> {
        Ok(S::assemble(
            model,
            metrics.decode(row, &mut aliases.iter())?,
        ))
    }
}

impl<M: HasColumns, S: AnnotationRecord<M>, A: RecordMetrics<M, S>> Layout<M, A>
    for NamedAnnotation<S, false>
{
    type Item = M;
    const PROJECT: bool = false;
    fn validate() -> Result<()> {
        validate::<M, S>()
    }
    fn decode(model: M, _: &A, _: &Row, _: &[String]) -> Result<M> {
        Ok(model)
    }
}

impl<M: HasColumns> QuerySet<M> {
    /// Add named relationship measures, returning the declared result record.
    pub fn annotate_as<S: AnnotationRecord<M>>(
        self,
    ) -> Annotated<M, impl RecordMetrics<M, S>, NamedAnnotation<S, true>> {
        Annotated::build(self, S::measures())
    }

    /// Use named measures in filters or ordering, returning just the parent.
    pub fn alias<S: AnnotationRecord<M>>(
        self,
    ) -> Annotated<M, impl RecordMetrics<M, S>, NamedAnnotation<S, false>> {
        Annotated::build(self, S::measures())
    }
}

#[doc(hidden)]
pub enum NamedFilter<M, S> {
    Parent(Filter<M>),
    Metric(MetricFilter<S>),
}

impl<M, S> From<MetricFilter<S>> for NamedFilter<M, S> {
    fn from(condition: MetricFilter<S>) -> Self {
        Self::Metric(condition)
    }
}
impl<M, S> From<Filter<M>> for NamedFilter<M, S> {
    fn from(condition: Filter<M>) -> Self {
        Self::Parent(condition)
    }
}
impl<M, S> From<Column<M, bool>> for NamedFilter<M, S> {
    fn from(flag: Column<M, bool>) -> Self {
        Self::Parent(flag.into())
    }
}

impl<M: HasColumns, S: AnnotationRecord<M>, A: RecordMetrics<M, S>, const PROJECT: bool>
    Annotated<M, A, NamedAnnotation<S, PROJECT>>
where
    NamedAnnotation<S, PROJECT>: Layout<M, A>,
{
    /// Apply an annotation condition or a parent filter. Keep parent
    /// predicates and metric tests in separate calls to identify their phase.
    #[must_use]
    pub fn filter<P: Into<NamedFilter<M, S>>>(self, select: impl FnOnce(&S::Columns) -> P) -> Self {
        match select(&S::columns(A::keys::<S>(&mut MetricSlots(0)))).into() {
            NamedFilter::Parent(condition) => self.filter_expr(condition),
            NamedFilter::Metric(condition) => self.add_filter(condition),
        }
    }

    /// Order by measures or local parent columns, then the parent key.
    #[must_use]
    pub fn order_by<K: OrderTerms<MetricOrder<M, S>>>(
        self,
        select: impl FnOnce(&S::Columns) -> K,
    ) -> Self {
        self.sort_metrics(select(&S::columns(A::keys::<S>(&mut MetricSlots(0)))))
    }
}
