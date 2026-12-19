//! The caller owns the write transaction. Successful audits and event creation
//! have exactly the same visibility as the model change.
use serde::Serialize;
use sqlx::{SqliteConnection, SqlitePool};

use crate::{Error, Result};

pub(crate) const AUDIT_SCHEMA: &str = r#"
CREATE TABLE nuages_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    request_id TEXT NOT NULL,
    actor_id INTEGER NOT NULL,
    resource TEXT NOT NULL,
    object_id INTEGER NOT NULL,
    action TEXT NOT NULL,
    changed_fields TEXT NOT NULL,
    version INTEGER,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX nuages_audit_object ON nuages_audit(resource, object_id, id);
"#;
pub(crate) const JOB_SCHEMA: &str = r#"
CREATE TABLE nuages_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    resource TEXT NOT NULL,
    object_id INTEGER NOT NULL,
    action TEXT NOT NULL,
    version INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    ready_at INTEGER NOT NULL DEFAULT (unixepoch()),
    delivered_at INTEGER,
    UNIQUE(resource, object_id, action, version)
);
CREATE INDEX nuages_jobs_ready ON nuages_outbox(delivered_at, ready_at, id);
CREATE TABLE nuages_notification (
    event_id INTEGER PRIMARY KEY REFERENCES nuages_outbox(id) ON DELETE RESTRICT,
    delivered_at INTEGER NOT NULL DEFAULT (unixepoch())
);
"#;

pub(crate) struct Event<'a> {
    pub request_id: &'a str,
    pub actor: i64,
    pub resource: &'a str,
    pub id: i64,
    pub action: &'a str,
    pub fields: &'a [&'a str],
    pub revision: Option<i64>,
}

impl Event<'_> {
    pub(crate) async fn record(
        &self,
        conn: &mut SqliteConnection,
        audit: bool,
        notify: bool,
    ) -> Result<()> {
        if audit {
            sqlx::query("INSERT INTO nuages_audit(request_id,actor_id,resource,object_id,action,changed_fields,version)
                         VALUES (?, ?, ?, ?, ?, ?, ?)")
                .bind(self.request_id)
                .bind(self.actor)
                .bind(self.resource)
                .bind(self.id)
                .bind(self.action)
                .bind(serde_json::to_string(self.fields)?)
                .bind(self.revision)
                .execute(&mut *conn).await?;
        }
        if notify {
            sqlx::query(
                "INSERT INTO nuages_outbox(resource,object_id,action,version) VALUES(?,?,?,?)",
            )
            .bind(self.resource)
            .bind(self.id)
            .bind(self.action)
            .bind(
                self.revision
                    .ok_or(Error::Invalid("event requires revision"))?,
            )
            .execute(&mut *conn)
            .await?;
        }
        Ok(())
    }
}

/// A local notice deliberately contains no request data or user-provided text.
#[derive(Debug, Clone, Serialize)]
pub struct Notification {
    pub event_id: i64,
    pub resource: String,
    pub object_id: String,
    pub action: String,
    pub version: i64,
}

#[derive(Clone)]
pub struct Jobs(pub(crate) SqlitePool);

impl Jobs {
    /// Deliver one pending notice. The worker and receipt share a short SQLite
    /// transaction. A remote sink would have to deduplicate using the event id.
    pub async fn deliver_one(&self) -> Result<bool> {
        // The usual idle poll is a read. Only reserve the SQLite writer
        // when a notice may be due, then choose it again under the lock.
        let pending: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM nuages_outbox
             WHERE delivered_at IS NULL AND ready_at <= unixepoch())",
        )
        .fetch_one(&self.0)
        .await?;
        if !pending {
            return Ok(false);
        }
        let mut tx = self.0.begin_with("BEGIN IMMEDIATE").await?;
        let next = sqlx::query_as::<_, (i64, i64)>(
            "SELECT id, attempts FROM nuages_outbox WHERE delivered_at IS NULL
             AND ready_at <= unixepoch() ORDER BY ready_at, id LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((id, attempts)) = next else {
            tx.rollback().await?;
            return Ok(false);
        };
        let receipt = sqlx::query(
            "INSERT INTO nuages_notification(event_id) VALUES(?) ON CONFLICT(event_id) DO NOTHING",
        )
        .bind(id)
        .execute(&mut *tx)
        .await;
        match receipt {
            Ok(_) => {
                sqlx::query("UPDATE nuages_outbox SET delivered_at=unixepoch() WHERE id=?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                Ok(true)
            }
            Err(err) => {
                // Don't retain a failed sink write even on a partial failure.
                tx.rollback().await?;
                let delay = 1_i64 << attempts.clamp(0, 8);
                sqlx::query(
                    "UPDATE nuages_outbox SET ready_at=unixepoch()+?,attempts=attempts+1
                             WHERE id=? AND delivered_at IS NULL AND attempts=?",
                )
                .bind(delay)
                .bind(id)
                .bind(attempts)
                .execute(&self.0)
                .await?;
                Err(err.into())
            }
        }
    }

    pub async fn notifications(&self) -> Result<Vec<Notification>> {
        let rows = sqlx::query_as::<_, (i64, String, i64, String, i64)>(
            "SELECT o.id,o.resource,o.object_id,o.action,o.version FROM nuages_outbox o
             JOIN nuages_notification n ON n.event_id=o.id ORDER BY n.delivered_at,o.id",
        )
        .fetch_all(&self.0)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(event_id, resource, id, action, version)| Notification {
                event_id,
                resource,
                object_id: id.to_string(),
                action,
                version,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_empty_queue_can_be_polled_during_an_unrelated_write() -> Result<()> {
        use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};

        let dir = tempfile::tempdir()?;
        let pool = sqlx::SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("jobs.db"))
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .busy_timeout(std::time::Duration::ZERO),
        )
        .await?;
        sqlx::raw_sql(JOB_SCHEMA).execute(&pool).await?;
        let jobs = Jobs(pool.clone());
        let mut writer = pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("INSERT INTO nuages_outbox(resource,object_id,action,version) VALUES('blog',1,'notify',2)")
            .execute(&mut *writer).await?;
        // The unfinished event is invisible and the worker takes no write lock.
        assert!(!jobs.deliver_one().await?);
        writer.commit().await?;
        assert!(jobs.deliver_one().await?);
        pool.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn worker_persists_retry_and_deduplicates_receipts() -> Result<()> {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await?;
        sqlx::raw_sql(JOB_SCHEMA).execute(&pool).await?;
        let jobs = Jobs(pool.clone());
        sqlx::query("INSERT INTO nuages_outbox(resource,object_id,action,version) VALUES('blog',1,'notify',2)")
            .execute(&pool).await?;
        sqlx::raw_sql(
            "CREATE TRIGGER fail_notice BEFORE INSERT ON nuages_notification
            BEGIN SELECT RAISE(ABORT, 'offline'); END;",
        )
        .execute(&pool)
        .await?;
        assert!(jobs.deliver_one().await.is_err());
        assert!(jobs.notifications().await?.is_empty());
        let row = sqlx::query_as::<_, (i64, bool)>(
            "SELECT attempts,delivered_at IS NULL FROM nuages_outbox",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(row, (1, true));
        sqlx::raw_sql("DROP TRIGGER fail_notice; UPDATE nuages_outbox SET ready_at=0;")
            .execute(&pool)
            .await?;
        assert!(jobs.deliver_one().await?);
        sqlx::query("UPDATE nuages_outbox SET delivered_at=NULL")
            .execute(&pool)
            .await?;
        assert!(jobs.deliver_one().await?);
        assert!(!jobs.deliver_one().await?);
        assert_eq!(jobs.notifications().await?.len(), 1);
        Ok(())
    }
}
