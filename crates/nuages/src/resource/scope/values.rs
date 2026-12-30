//! Bound projections use the same caller-owned snapshot and the same
//! scalar visibility checks as named resource projections.
use super::{PageRequest, ReadScope};
use crate::{
    Result,
    data::{BoundedRows, Bounds, Model, Page, ProjectionWindow, Selection, ValueRows},
};
use std::future::IntoFuture;

pub enum ValueWindow {
    Page(PageRequest),
    Range {
        limit: Option<u32>,
        offset: Option<u32>,
    },
}

impl ValueWindow {
    pub(in crate::resource) fn checked(self, maximum: u32) -> Result<ProjectionWindow> {
        Ok(match self {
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
