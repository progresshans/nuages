use std::{any::TypeId, collections::HashSet, sync::Arc};

use sqlx::{Sqlite, SqliteConnection, SqlitePool};

use super::{Assignment, Key, Model, Page, Query, Revision, query};
use crate::error::{Error, Result};

/// Application-owned storage transaction. Only models registered for direct
/// storage are accessible, including inside relationship predicates. Mounted
/// resources and audited models must use their policy-aware service commands.
///
/// Call `commit` after all steps succeed. Returning early with `?` drops the
/// transaction and rolls it back. Use `rollback` to wait for explicit rollback.
pub struct Transaction {
    inner: sqlx::Transaction<'static, Sqlite>,
    storage: Arc<HashSet<TypeId>>,
}

impl Transaction {
    pub(crate) async fn begin(pool: &SqlitePool, storage: Arc<HashSet<TypeId>>) -> Result<Self> {
        let inner = pool.begin_with("BEGIN IMMEDIATE").await?;
        Ok(Self { inner, storage })
    }

    fn authorize<M: Model>(&self) -> Result<()> {
        if M::AUDIT_REQUIRED || !self.storage.contains(&TypeId::of::<M>()) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    fn connection<M: Model>(&mut self, query: &Query<M>) -> Result<&mut SqliteConnection> {
        self.authorize::<M>()?;
        if !query.permits_relations(&self.storage) {
            return Err(Error::Forbidden);
        }
        Ok(&mut self.inner)
    }

    pub async fn insert<M: Model>(&mut self, values: Vec<Assignment<M>>) -> Result<M> {
        self.authorize::<M>()?;
        query::insert(&mut self.inner, values).await
    }

    pub async fn get<M: Model>(&mut self, query: &Query<M>, id: Key<M>) -> Result<M> {
        query.get(self.connection(query)?, id).await
    }

    pub async fn one<M: Model>(&mut self, query: &Query<M>) -> Result<M> {
        query.one(self.connection(query)?).await
    }

    pub async fn first<M: Model>(&mut self, query: &Query<M>) -> Result<Option<M>> {
        query.first(self.connection(query)?).await
    }

    pub async fn all<M: Model>(&mut self, query: &Query<M>) -> Result<Vec<M>> {
        query.all(self.connection(query)?).await
    }

    pub async fn page<M: Model>(
        &mut self,
        query: &Query<M>,
        number: u32,
        size: u32,
    ) -> Result<Page<M>> {
        query.page(self.connection(query)?, number, size).await
    }

    pub async fn keys<M: Model>(&mut self, query: &Query<M>) -> Result<Vec<Key<M>>> {
        query.keys(self.connection(query)?).await
    }

    pub async fn count<M: Model>(&mut self, query: &Query<M>) -> Result<i64> {
        query.count(self.connection(query)?).await
    }

    pub async fn exists<M: Model>(&mut self, query: &Query<M>) -> Result<bool> {
        query.exists(self.connection(query)?).await
    }

    pub async fn update<M: Model>(
        &mut self,
        query: &Query<M>,
        id: Key<M>,
        expected: Option<Revision>,
        values: Vec<Assignment<M>>,
    ) -> Result<M> {
        query
            .update(self.connection(query)?, id, expected, values)
            .await
    }

    pub async fn delete<M: Model>(
        &mut self,
        query: &Query<M>,
        id: Key<M>,
        expected: Option<Revision>,
    ) -> Result<()> {
        query.delete(self.connection(query)?, id, expected).await
    }

    pub async fn commit(self) -> Result<()> {
        self.inner.commit().await.map_err(|_| Error::CommitUnknown)
    }

    pub async fn rollback(self) -> Result<()> {
        Ok(self.inner.rollback().await?)
    }
}
