//! Exact, all-or-nothing edits for storage models. Keep the same rollback
//! guard as insert_many, including when a caller drops a pending operation.
use super::{Assignment, Model, QuerySet, Result, Revision, Transaction};

impl Transaction {
    /// Apply different assignments to each selected key. Each tuple has the
    /// same (key, expected revision, assignments) as [Self::update]. The
    /// assignment lists may differ. Revisioned rows advance once, including
    /// rows whose assignments are empty. Unversioned rows require a change.
    ///
    /// Each key must occur once and match the query. A missing or filtered
    /// key returns [crate::Error::NotFound]. A visible row with an old revision
    /// returns [crate::Error::StaleVersion]. As with [Self::insert_many], propagate
    /// an error or use [Self::savepoint] to recover the entire batch.
    pub async fn update_many<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        changes: Vec<(M::Id, Option<Revision>, Vec<Assignment<M>>)>,
    ) -> Result<usize> {
        self.require_write()?;
        let query = self.prepare(query)?;
        self.rollback_only = true;
        let count = query.update_many(&mut self.inner, changes).await?;
        self.rollback_only = false;
        #[cfg(feature = "cache")]
        if count > 0 {
            self.cache_changed::<M>();
        }
        Ok(count)
    }

    /// Delete distinct (key, expected revision) pairs under the same conditions
    /// as [Self::delete]. All keys must match before the first deletion. The
    /// count includes each requested row once, even when a cascade deletes
    /// it, and excludes any additional rows deleted by foreign key actions.
    /// Foreign keys still enforce Restrict, Cascade and SetNull. Missing rows,
    /// stale revisions and failed constraints prevent a partial commit.
    pub async fn delete_many<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        keys: &[(M::Id, Option<Revision>)],
    ) -> Result<usize> {
        self.require_write()?;
        let query = self.prepare(query)?;
        self.rollback_only = true;
        let ids = query.delete_many(&mut self.inner, keys).await?;
        #[cfg(feature = "images")]
        if self.storage.command_image == Some(std::any::TypeId::of::<M>()) {
            self.media
                .as_ref()
                .ok_or(crate::Error::Storage)?
                .detach_many(&mut self.inner, M::TABLE, &ids)
                .await?;
        }
        self.rollback_only = false;
        #[cfg(feature = "cache")]
        if !ids.is_empty() {
            self.cache_changed::<M>();
        }
        Ok(ids.len())
    }

    /// Delete matching unversioned rows in a single statement. To supply
    /// expected revisions or retire images, use [Self::delete_many].
    /// The count excludes changes performed by foreign key actions.
    pub async fn delete_where<M: Model>(&mut self, query: &QuerySet<M>) -> Result<u64> {
        self.require_write()?;
        let query = self.prepare(query)?;
        #[cfg(feature = "images")]
        if self.storage.command_image == Some(std::any::TypeId::of::<M>()) {
            return Err(crate::Error::Invalid("use delete_many for image owners"));
        }
        self.rollback_only = true;
        let count = query.delete_where(&mut self.inner).await?;
        self.rollback_only = false;
        #[cfg(feature = "cache")]
        if count > 0 {
            self.cache_changed::<M>();
        }
        Ok(count)
    }
}
