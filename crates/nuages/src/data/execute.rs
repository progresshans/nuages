//! Model terminals compose the same Query used by explicit transactions.
//! A reusable query never stores the selected app, identity or a database row.
use super::{
    Assignment, BoundedRows, Column, CursorKey, CursorPage, Filter, FromQuery, HasColumns,
    Measures, Model, Page, Query, Result, Revision, current::access,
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

/// A typed projection over an unevaluated storage query. The parent and
/// related rows share one snapshot. Use [crate::ReadScope] for mounted data.
#[must_use]
pub struct Selected<M, V> {
    query: Query<M>,
    marker: PhantomData<fn() -> V>,
}

impl<M: Model, V: FromQuery<M>> Selected<M, V> {
    pub fn filter<P>(mut self, predicate: impl FnOnce(&M::Columns) -> P) -> Self
    where
        M: HasColumns,
        P: Into<Filter<M>>,
    {
        self.query = self.query.filter_with(predicate);
        self
    }

    pub async fn page(&self, number: u32, size: u32) -> Result<Page<V>> {
        access(Snapshot, async |tx| {
            V::__page(&self.query, tx, number, size).await
        })
        .await
    }

    /// An exact primary key narrows the parent before related rows are read.
    pub async fn get(&self, id: M::Id) -> Result<V> {
        let id_column = Column::<M, M::Id>::__new(M::field("id")?);
        let query = self.query.refine(id_column.eq(id));
        let result = access(Snapshot, async |tx| V::__page(&query, tx, 1, 1).await).await?;
        single(result)
    }

    pub async fn first(&self) -> Result<Option<V>> {
        Ok(self.page(1, 1).await?.items.into_iter().next())
    }

    pub async fn one(&self) -> Result<V> {
        single(self.page(1, 1).await?)
    }
}

fn single<V>(mut page: Page<V>) -> Result<V> {
    if page.has_next || page.items.len() > 1 {
        return Err(Error::MultipleObjects);
    }
    page.items.pop().ok_or(Error::NotFound)
}
