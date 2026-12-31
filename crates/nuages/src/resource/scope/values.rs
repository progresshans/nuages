//! Bound projections use the same caller-owned snapshot and the same
//! scalar visibility checks as named resource projections.
use super::{PageRequest, ReadScope, sealed::Source};
use crate::resource::report::ReadMode;
use crate::{
    Result,
    data::{
        BoundedRows, Bounds, CursorKey, CursorPage, Filter, Model, Page, ProjectionWindow,
        QueryScope, Selection, ValueRows, lookup,
    },
};
use std::future::IntoFuture;

pub enum ValueWindow {
    Key,
    Page(PageRequest),
    Range {
        limit: Option<u32>,
        offset: Option<u32>,
    },
}

impl ValueWindow {
    pub(in crate::resource) fn mode(&self) -> ReadMode {
        match self {
            Self::Key => ReadMode::Keys,
            _ => ReadMode::Collection,
        }
    }

    pub(in crate::resource) fn checked(self, maximum: u32) -> Result<ProjectionWindow> {
        Ok(match self {
            Self::Key => ProjectionWindow::page(1, 1),
            Self::Page(page) => {
                let window = page.window(maximum)?;
                ProjectionWindow::page(window.number, window.size)
            }
            Self::Range { limit, offset } => {
                let bounds = Bounds { limit, offset };
                bounds.resource_limit(maximum)?;
                ProjectionWindow::rows(bounds)
            }
        })
    }
}

impl From<Bounds> for ValueWindow {
    fn from(bounds: Bounds) -> Self {
        Self::Range {
            limit: bounds.limit,
            offset: bounds.offset,
        }
    }
}

impl<M: Model, S: Selection<M>, Q: ReadScope<M>> ValueRows<M, S, Q> {
    /// Reborrow the same source, preserving the columns and DISTINCT.
    pub fn branch(&mut self) -> ValueRows<M, S, impl ReadScope<M> + '_> {
        let mut branch = self.source.query.branch().values_expr(self.source.columns);
        branch.source.distinct = self.source.distinct;
        branch
    }

    /// Read one key or a positional batch on the authorized source. Key
    /// visibility is required even when the key is omitted from the result.
    /// A batch keeps one slot per key, independently of the page size.
    pub async fn get<K: lookup::Keys<M>>(
        &mut self,
        keys: K,
    ) -> Result<lookup::Rows<M, K, S::Output>> {
        lookup::read!(self, keys, M, S::Output)
    }

    async fn get_one(&mut self, id: M::Id) -> Result<S::Output> {
        let mut source = self
            .source
            .query
            .branch()
            .filter_expr(Filter::<M>::by_id(id)?);
        source
            .value_page(self.source.columns, self.source.distinct, ValueWindow::Key)
            .await?
            .exactly_one()
    }

    async fn get_many(&mut self, ids: &[M::Id]) -> Result<Vec<Option<S::Output>>> {
        self.source
            .query
            .value_many(
                self.source.columns,
                self.source.distinct,
                ids,
                std::convert::identity,
            )
            .await
    }

    /// Read at most one visible result, preserving a selected NULL.
    pub async fn first(&mut self) -> Result<Option<S::Output>> {
        Ok(self
            .source
            .query
            .value_page(
                self.source.columns,
                self.source.distinct,
                Bounds::FIRST.into(),
            )
            .await?
            .items
            .pop())
    }

    /// Detect duplicate visible results with one lookahead, even on a
    /// resource whose registered page size is one.
    pub async fn one(&mut self) -> Result<S::Output> {
        self.page((1, 1)).await?.exactly_one()
    }

    /// Use the resource's default page size or explicitly request a smaller one.
    pub async fn page(&mut self, page: impl Into<PageRequest> + Send) -> Result<Page<S::Output>> {
        self.source
            .query
            .value_page(
                self.source.columns,
                self.source.distinct,
                ValueWindow::Page(page.into()),
            )
            .await
    }

    /// Use the mount's page size and the same visible order and key checks
    /// as a scalar view. DISTINCT results require a numbered page.
    pub async fn cursor_page(
        &mut self,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<S::Output>> {
        let columns = *self.cursor_columns()?;
        self.source
            .query
            .__project_cursor(columns, key, after)
            .await
    }

    pub async fn count(&mut self) -> Result<i64> {
        self.source
            .query
            .value_cardinality(self.source.columns, self.source.distinct, false)
            .await
    }

    pub async fn exists(&mut self) -> Result<bool> {
        Ok(self
            .source
            .query
            .value_cardinality(self.source.columns, self.source.distinct, true)
            .await?
            != 0)
    }
}

impl<M: Model, S: Selection<M>, Q: ReadScope<M>> BoundedRows<M, ValueRows<M, S, Q>> {
    pub async fn all(&mut self) -> Result<Vec<S::Output>> {
        let source = &mut self.query.source;
        Ok(source
            .query
            .value_page(source.columns, source.distinct, self.bounds.into())
            .await?
            .items)
    }
}

impl<M: Model, S: Selection<M> + 'static, Q: ReadScope<M>> IntoFuture
    for BoundedRows<M, ValueRows<M, S, Q>>
{
    type Output = Result<Vec<S::Output>>;
    type IntoFuture = Q::RangeFuture<S::Output>;

    fn into_future(self) -> Self::IntoFuture {
        let source = self.query.source;
        source
            .query
            .collect_values(source.columns, source.distinct, self.bounds.into())
    }
}
