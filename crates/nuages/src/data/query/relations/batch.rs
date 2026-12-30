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
pub trait BatchProjection<M: Model>: sealed::Child + Send {
    type Output: Send + 'static;
    #[doc(hidden)]
    fn __joined<'q>(self) -> Result<JoinedQuery<'q, M, Self::Output>>
    where
        Self: 'q;
}

impl<M, S> sealed::Child for Projection<'_, M, S> {}
impl<M: Model, S: Selection<M>> BatchProjection<M> for Projection<'_, M, S> {
    type Output = S::Output;

    fn __joined<'q>(self) -> Result<JoinedQuery<'q, M, Self::Output>>
    where
        Self: 'q,
    {
        JoinedQuery::new(self)
    }
}

impl<M, V> sealed::Child for JoinedQuery<'_, M, V> {}
impl<M: Model, V: Send + 'static> BatchProjection<M> for JoinedQuery<'_, M, V> {
    type Output = V;

    fn __joined<'q>(self) -> Result<JoinedQuery<'q, M, V>>
    where
        Self: 'q,
    {
        Ok(self)
    }
}

impl<M, V> sealed::Child for &Selected<M, V> {}
impl<M: Model, V: BatchResult<M>> BatchProjection<M> for &Selected<M, V> {
    type Output = V;

    fn __joined<'q>(self) -> Result<JoinedQuery<'q, M, V>>
    where
        Self: 'q,
    {
        V::__joined(&self.source)
    }
}
