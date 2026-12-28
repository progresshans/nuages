//! Model terminals compose the same Query used by explicit transactions.
//! A reusable query never stores the selected app, identity or a database row.
use super::{
    Assignment, BoundedRows, Column, CursorKey, CursorPage, Filter, FromQuery, HasColumns,
    Measures, Model, Order, OrderTerms, Page, Query, QueryScope, QuerySource, Result, Revision,
    current::access,
};
use crate::{
    Error,
    db::TxMode::{Snapshot, Write},
};
use std::marker::PhantomData;

impl<M: Model> Query<M> {
    /// Read by primary key without discarding any filters.
    pub async fn get(&self, id: M::Id) -> Result<M> {
        access(Snapshot, async |tx| tx.get(self, id).await).await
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

    /// Keep this query's predicates and ordering when choosing a named result.
    pub fn select<V: FromQuery<M>>(self) -> Selected<M, V> {
        Selected {
            query: self,
            marker: PhantomData,
        }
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

/// A typed projection over an unevaluated storage query. [QueryScope] and
/// named queries continue to refer to the source model after selection.
/// Use [crate::ReadScope] for mounted data.
#[must_use]
pub struct Selected<M, V> {
    query: Query<M>,
    marker: PhantomData<fn() -> V>,
}

impl<M, V> Clone for Selected<M, V> {
    fn clone(&self) -> Self {
        Self {
            query: self.query.clone(),
            marker: PhantomData,
        }
    }
}

impl<M: Model, V: FromQuery<M>> QuerySource<M> for Selected<M, V> {}

impl<M: Model, V: FromQuery<M>> QueryScope<M> for Selected<M, V> {
    fn filter(self, condition: impl Into<Filter<M>>) -> Self {
        self.query.filter(condition).select()
    }

    fn order_by(self, order: impl OrderTerms<Order<M>>) -> Self {
        self.query.order_by(order).select()
    }

    fn then_by(self, order: impl OrderTerms<Order<M>>) -> Self {
        self.query.then_by(order).select()
    }

    fn clear_ordering(self) -> Self {
        self.query.clear_ordering().select()
    }
}

impl<M: Model, V: FromQuery<M>> Selected<M, V> {
    /// Closure shorthand for [QueryScope::filter_with].
    pub fn filter<P>(self, predicate: impl FnOnce(&M::Columns) -> P) -> Self
    where
        M: HasColumns,
        P: Into<Filter<M>>,
    {
        self.filter_with(predicate)
    }

    /// Add a typed predicate on a reusable branch without cloning any rows.
    pub fn refine(&self, condition: impl Into<Filter<M>>) -> Self {
        self.query.refine(condition.into()).select()
    }

    pub async fn page(&self, number: u32, size: u32) -> Result<Page<V>> {
        access(Snapshot, async |tx| {
            V::__page(&self.query, tx, number, size, false).await
        })
        .await
    }

    /// An exact primary key narrows the parent before related rows are read.
    pub async fn get(&self, id: M::Id) -> Result<V> {
        let id_column = Column::<M, M::Id>::__new(M::field("id")?);
        let query = self.query.refine(id_column.eq(id));
        single(&query).await
    }

    pub async fn first(&self) -> Result<Option<V>> {
        Ok(self.page(1, 1).await?.items.into_iter().next())
    }

    /// Require one parent. Detect a duplicate before loading collections.
    pub async fn one(&self) -> Result<V> {
        single(&self.query).await
    }
}

async fn single<M: Model, V: FromQuery<M>>(query: &Query<M>) -> Result<V> {
    let mut page = access(Snapshot, async |tx| V::__page(query, tx, 1, 1, true).await).await?;
    if page.has_next || page.items.len() > 1 {
        return Err(Error::MultipleObjects);
    }
    page.items.pop().ok_or(Error::NotFound)
}
