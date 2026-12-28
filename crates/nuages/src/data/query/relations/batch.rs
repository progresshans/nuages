//! Use the same SQL plan for a child selection and an ordinary joined page.
//! The complete child may include to-one joins, but cannot multiply rows.
use super::{JoinedQuery, Model, Projection, Selection};
use crate::{
    Result,
    data::{BatchResult, Selected},
};

mod sealed {
    pub trait Child {}
}

/// A typed child projection for [crate::data::Transaction::prefetch].
/// Supply a column projection, a joined projection, or borrow a named
/// `select::<T>()` with local columns and optional to-one references.
pub trait BatchProjection<'q, M: Model>: sealed::Child + Send {
    type Output: Send + 'static;
    #[doc(hidden)]
    fn __joined(self) -> Result<JoinedQuery<'q, M, Self::Output>>;
}

impl<M, S> sealed::Child for Projection<'_, M, S> {}
impl<'q, M: Model, S: Selection<M>> BatchProjection<'q, M> for Projection<'q, M, S> {
    type Output = S::Output;

    fn __joined(self) -> Result<JoinedQuery<'q, M, Self::Output>> {
        JoinedQuery::new(self)
    }
}

impl<M, V> sealed::Child for JoinedQuery<'_, M, V> {}
impl<'q, M: Model, V: Send + 'static> BatchProjection<'q, M> for JoinedQuery<'q, M, V> {
    type Output = V;

    fn __joined(self) -> Result<JoinedQuery<'q, M, V>> {
        Ok(self)
    }
}

impl<M, V> sealed::Child for &Selected<M, V> {}
impl<'q, M: Model, V: BatchResult<M>> BatchProjection<'q, M> for &'q Selected<M, V> {
    type Output = V;

    fn __joined(self) -> Result<JoinedQuery<'q, M, V>> {
        V::__joined(&self.query)
    }
}
