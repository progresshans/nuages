use std::{panic::AssertUnwindSafe, sync::Arc};

use super::{Error, Result, Transaction};

// Borrow the owner through the guard so unwinding and cancellation poison
// the transaction without borrowing its connection during the user's work.
struct Pending<'a, Owner> {
    owner: &'a mut Owner,
    transaction: fn(&mut Owner) -> Result<&mut Transaction>,
    finished: bool,
}

impl<Owner> Drop for Pending<'_, Owner> {
    fn drop(&mut self) {
        if !self.finished {
            // An implicit inner future owns the connection while running.
            // Dropping it with an empty outer slot already aborts the unit.
            let Ok(tx) = (self.transaction)(self.owner) else {
                return;
            };
            tx.rollback_only = true;
            // A dropped savepoint may have been suspended in application
            // work with no driver flight to release the stopped lease.
            let _ = tx.inner.check_deadline();
        }
    }
}

impl Transaction {
    /// Run a nested operation on this connection. Success releases its
    /// savepoint. Returning an error rolls back just this operation and
    /// discards its callbacks, including those of successful children.
    ///
    /// The organization remains fixed for the transaction. A membership
    /// granted inside a rolled-back savepoint cannot authorize later work.
    /// A transaction deadline covers the nested future. Cancellation drops
    /// that future and stops the whole transaction.
    /// Dropping the future after it starts, unwinding, or failing to restore
    /// the savepoint prevents the outer transaction from committing. Call
    /// [Self::rollback] to wait for the whole transaction to roll back.
    pub async fn savepoint<T>(
        &mut self,
        work: impl AsyncFnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        Self::savepoint_for(self, |tx| Ok(tx), work).await
    }

    pub(crate) async fn savepoint_for<Owner, T>(
        owner: &mut Owner,
        transaction: fn(&mut Owner) -> Result<&mut Self>,
        work: impl AsyncFnOnce(&mut Owner) -> Result<T>,
    ) -> Result<T> {
        let tx = transaction(owner)?;
        tx.check_ready()?;
        let deadline = tx.inner.deadline()?.cloned();
        let depth = tx
            .active_savepoint
            .as_deref()
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(Error::Invalid("savepoint depth"))?;
        let token = Arc::new(depth);
        let previous = tx.active_savepoint.replace(token.clone());
        let membership = tx.membership;
        let keep = tx.callbacks.len();
        #[cfg(feature = "cache")]
        let cache_keep = tx.cache_changes.len();
        let mut pending = Pending {
            owner,
            transaction,
            finished: false,
        };
        transaction(pending.owner)?.inner.savepoint(depth).await?;
        let outcome = {
            let operation = work(&mut *pending.owner);
            match deadline {
                Some(limit) => limit.wait(operation).await,
                None => Ok(operation.await),
            }
        };
        let tx = transaction(pending.owner)?;
        let mut result = outcome.map_err(|stop| Error::from(tx.inner.interrupt(stop)))?;
        tx.inner.check_deadline()?;

        // An unfinished child, or a transaction exchanged during the call,
        // must never release a different savepoint at the same depth.
        if !tx
            .active_savepoint
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &token))
        {
            return Err(Error::Storage);
        }
        if result.is_ok() {
            if tx.requires_rollback() {
                result = Err(Error::Storage);
            } else if let Err(error) = tx.inner.release(depth).await {
                // A failed release is recoverable only after the server
                // confirms rollback to this exact savepoint.
                result = Err(error.into());
            }
        }
        if result.is_err() {
            // A deadlock may have already destroyed every savepoint. Preserve
            // the victim's error and require a full rollback on both servers.
            if tx.inner.restart_required() {
                return result;
            }
            if let Err(error) = tx.inner.rollback_to(depth).await {
                tracing::error!(depth, "savepoint rollback failed, outer rollback required");
                return Err(error.into());
            }
            tx.callbacks.truncate(keep);
            #[cfg(feature = "cache")]
            tx.cache_changes.truncate(cache_keep);
            // PostgreSQL releases locks acquired inside the savepoint.
            // Never continue with a membership whose row lock was undone.
            if tx.membership != membership {
                tx.deny_membership();
            }
        }
        tx.active_savepoint = previous;
        tx.rollback_only = false;
        pending.finished = true;
        result
    }

    /// Schedule a short synchronous action (such as cache invalidation)
    /// after the outermost write commits successfully. Actions run in order,
    /// after releasing the connection. Rollback and an unknown commit outcome
    /// discard the queue. Use the transactional outbox for durable delivery.
    ///
    /// A callback panic is logged on unwinding builds. The completed commit
    /// stays successful and the remaining callbacks still run.
    pub fn after_commit(&mut self, callback: impl FnOnce() + Send + 'static) -> Result<()> {
        self.require_write()?;
        self.callbacks.push(Box::new(callback));
        Ok(())
    }
}

pub(super) fn run_callbacks(callbacks: Vec<Box<dyn FnOnce() + Send>>) {
    for callback in callbacks {
        if std::panic::catch_unwind(AssertUnwindSafe(callback)).is_err() {
            tracing::error!("after_commit callback panicked after a successful commit");
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::db::{Pool, TxMode, query};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn an_unconfirmed_commit_does_not_fire_callbacks() -> Result<()> {
        let pool: Pool = sqlx::SqlitePool::connect("sqlite::memory:").await?.into();
        let mut tx = Transaction::begin(&pool, Default::default(), TxMode::Write, None).await?;
        // A deferred foreign key error reaches the driver only on COMMIT.
        for sql in [
            "CREATE TABLE parent (id INTEGER PRIMARY KEY)",
            "CREATE TABLE child (item INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)",
            "INSERT INTO child VALUES (1)",
        ] {
            query(sql).execute(tx.connection_mut()).await?;
        }
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        tx.after_commit(move || flag.store(true, Ordering::SeqCst))?;
        assert!(matches!(tx.commit().await, Err(Error::CommitUnknown)));
        assert!(!ran.load(Ordering::SeqCst));
        pool.close().await;
        Ok(())
    }

    #[cfg(panic = "unwind")]
    #[tokio::test]
    async fn a_panicking_callback_does_not_change_commit_or_stop_later_callbacks() -> Result<()> {
        let pool: Pool = sqlx::SqlitePool::connect("sqlite::memory:").await?.into();
        let mut tx = Transaction::begin(&pool, Default::default(), TxMode::Write, None).await?;
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        tx.after_commit(|| panic!("unavailable local cache"))?;
        tx.after_commit(move || flag.store(true, Ordering::SeqCst))?;
        tx.commit().await?;
        assert!(ran.load(Ordering::SeqCst));
        pool.close().await;
        Ok(())
    }
}
