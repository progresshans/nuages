use std::{any::TypeId, borrow::Cow, collections::HashSet, sync::Arc};

use super::{
    Assignment, Column, Key, Model, Page, Query, Revision, Store,
    query::{self, Scope},
};
use crate::{
    db::{Conn, Pool, Tx},
    error::{Error, Result},
};

/// Application-owned storage transaction. Only models registered for direct
/// storage are accessible, including inside relationship predicates. Mounted
/// resources and audited models must use their policy-aware service commands.
///
/// Call `commit` after all steps succeed. Returning early with `?` drops the
/// transaction and rolls it back. Use `rollback` to wait for explicit rollback.
pub struct Transaction {
    inner: Tx,
    storage: Arc<HashSet<TypeId>>,
    scope: Option<Scope>,
    #[cfg(feature = "images")]
    pub(crate) media: Option<crate::media::Media>,
    pub(crate) rollback_only: bool,
}

impl Transaction {
    pub(crate) async fn begin(pool: &Pool, storage: Arc<HashSet<TypeId>>) -> Result<Self> {
        let inner = pool.begin_write().await?;
        Ok(Self {
            inner,
            storage,
            scope: None,
            #[cfg(feature = "images")]
            media: None,
            rollback_only: false,
        })
    }

    pub(crate) fn connection_mut(&mut self) -> &mut Conn {
        &mut self.inner
    }

    fn authorize<M: Model>(&self) -> Result<()> {
        if self.rollback_only {
            return Err(Error::Storage);
        }
        if M::AUDIT_REQUIRED || !self.storage.contains(&TypeId::of::<M>()) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    /// Select the organization key once for this transaction. The caller
    /// verifies membership before selecting it. A scope is required even for
    /// reads through an EXISTS filter on an otherwise unscoped parent.
    pub fn scope<M: Model>(&mut self, key: Key<M>) -> Result<()> {
        self.authorize::<M>()?;
        let selected = Scope::new(key);
        if M::SCOPE.is_some() || self.scope.is_some_and(|active| active != selected) {
            return Err(Error::Forbidden);
        }
        self.scope = Some(selected);
        Ok(())
    }

    fn prepare<'q, M: Model>(&self, query: &'q Query<M>) -> Result<Cow<'q, Query<M>>> {
        self.authorize::<M>()?;
        if !query.permits_relations(&self.storage) {
            return Err(Error::Forbidden);
        }
        if self.scope.is_none() && M::SCOPE.is_none() {
            return Ok(Cow::Borrowed(query));
        }
        Ok(Cow::Owned(query.clone().in_scope(self.scope)?))
    }

    pub async fn insert<M: Model>(&mut self, values: Vec<Assignment<M>>) -> Result<M> {
        self.authorize::<M>()?;
        query::insert_scoped(&mut self.inner, values, self.scope).await
    }

    pub async fn get<M: Model>(&mut self, query: &Query<M>, id: Key<M>) -> Result<M> {
        self.prepare(query)?.get(&mut self.inner, id).await
    }

    /// Read a matching row while retaining the write lock until this
    /// transaction ends. SQLite already reserved the writer at begin.
    pub async fn lock<M: Model>(&mut self, query: &Query<M>, id: Key<M>) -> Result<M> {
        self.prepare(query)?
            .get_for_update(&mut self.inner, id)
            .await
    }

    /// Lock each selected row by ascending key on this connection. Missing
    /// and out-of-scope keys produce the same error.
    pub async fn lock_many<M: Model>(
        &mut self,
        query: &Query<M>,
        ids: &[Key<M>],
    ) -> Result<Vec<M>> {
        self.prepare(query)?.lock_many(&mut self.inner, ids).await
    }

    /// Write a single column on unversioned rows. A partial match or any
    /// failed chunk poisons the transaction, including when the future is dropped.
    pub async fn set_many<M: Model, T: Store>(
        &mut self,
        query: &Query<M>,
        column: Column<M, T>,
        changes: Vec<(Key<M>, T)>,
    ) -> Result<usize> {
        let query = self.prepare(query)?;
        self.rollback_only = true;
        let n = query.set_many(&mut self.inner, column, changes).await?;
        self.rollback_only = false;
        Ok(n)
    }

    /// Insert rows in input order without guessing generated keys. Read the
    /// results with an application key where a receipt needs those values.
    pub async fn insert_many<M: Model>(&mut self, rows: Vec<Vec<Assignment<M>>>) -> Result<usize> {
        self.authorize::<M>()?;
        self.rollback_only = true;
        let n = query::insert_many(&mut self.inner, rows, self.scope).await?;
        self.rollback_only = false;
        Ok(n)
    }

    /// Lock the single matching row, rejecting an empty or ambiguous result.
    pub async fn lock_one<M: Model>(&mut self, query: &Query<M>) -> Result<M> {
        self.prepare(query)?.single(&mut self.inner, true).await
    }

    pub async fn one<M: Model>(&mut self, query: &Query<M>) -> Result<M> {
        self.prepare(query)?.one(&mut self.inner).await
    }

    pub async fn first<M: Model>(&mut self, query: &Query<M>) -> Result<Option<M>> {
        self.prepare(query)?.first(&mut self.inner).await
    }

    pub async fn all<M: Model>(&mut self, query: &Query<M>) -> Result<Vec<M>> {
        self.prepare(query)?.all(&mut self.inner).await
    }

    pub async fn page<M: Model>(
        &mut self,
        query: &Query<M>,
        number: u32,
        size: u32,
    ) -> Result<Page<M>> {
        self.prepare(query)?
            .page(&mut self.inner, number, size)
            .await
    }

    pub async fn keys<M: Model>(&mut self, query: &Query<M>) -> Result<Vec<Key<M>>> {
        self.prepare(query)?.keys(&mut self.inner).await
    }

    pub async fn count<M: Model>(&mut self, query: &Query<M>) -> Result<i64> {
        self.prepare(query)?.count(&mut self.inner).await
    }

    pub async fn exists<M: Model>(&mut self, query: &Query<M>) -> Result<bool> {
        self.prepare(query)?.exists(&mut self.inner).await
    }

    pub async fn update<M: Model>(
        &mut self,
        query: &Query<M>,
        id: Key<M>,
        expected: Option<Revision>,
        values: Vec<Assignment<M>>,
    ) -> Result<M> {
        self.prepare(query)?
            .update(&mut self.inner, id, expected, values)
            .await
    }

    pub async fn delete<M: Model>(
        &mut self,
        query: &Query<M>,
        id: Key<M>,
        expected: Option<Revision>,
    ) -> Result<()> {
        let query = self.prepare(query)?;
        #[cfg(feature = "images")]
        if let Some(media) = &self.media {
            // A caller can cancel or catch an error between the two writes.
            // Never let it commit a deletion with the attachment still live.
            self.rollback_only = true;
            let result = query.delete(&mut self.inner, id, expected).await;
            if result.is_ok() {
                media.detach(&mut self.inner, M::TABLE, id.get()).await?;
            }
            self.rollback_only = false;
            return result;
        }
        query.delete(&mut self.inner, id, expected).await
    }

    pub async fn commit(self) -> Result<()> {
        if self.rollback_only {
            self.inner.rollback().await?;
            return Err(Error::Storage);
        }
        self.inner.commit().await.map_err(|_| Error::CommitUnknown)
    }

    pub async fn rollback(self) -> Result<()> {
        Ok(self.inner.rollback().await?)
    }
}
