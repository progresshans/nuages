//! The caller owns the write transaction. Successful audits and event creation
//! have exactly the same visibility as the model change.
pub(crate) mod scope;
pub(crate) mod target;

pub use scope::AuditScope;

pub(crate) use target::UUID_SCHEMA;

use crate::data::ObjectId;
use crate::db::{self, Conn, Dialect, Pool};
use serde::Serialize;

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
    pub id: ObjectId,
    pub action: &'a str,
    pub fields: &'a [&'a str],
    pub revision: Option<i64>,
}

impl Event<'_> {
    pub(crate) async fn record(
        &self,
        conn: &mut Conn,
        audit: bool,
        notify: bool,
        scope: AuditScope,
    ) -> Result<()> {
        if !audit && !notify {
            return Ok(());
        }
        let notification = if notify {
            Some(
                self.revision
                    .ok_or(Error::Invalid("event requires revision"))?,
            )
        } else {
            None
        };
        let object = target::register(conn, self.id).await?;
        if audit {
            let insert = db::query(
                "INSERT INTO nuages_audit(request_id,actor_id,resource,object_id,action,changed_fields,version)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(self.request_id)
            .bind(self.actor)
            .bind(self.resource)
            .bind(object)
            .bind(self.action)
            .bind(serde_json::to_string(self.fields)?)
            .bind(self.revision);
            scope.append(conn, insert).await?;
        }
        if let Some(version) = notification {
            let mysql = conn.dialect() == Dialect::MySql;
            let sql = if mysql {
                "INSERT INTO nuages_outbox(resource,object_id,action,version,event_key) VALUES(?,?,?,?,?)"
            } else {
                "INSERT INTO nuages_outbox(resource,object_id,action,version) VALUES(?,?,?,?)"
            };
            let mut insert = db::query(sql)
                .bind(self.resource)
                .bind(object)
                .bind(self.action)
                .bind(version);
            if mysql {
                use sha2::{Digest, Sha256};
                // Keep the original numeric encoding of integer events. UUID
                // identities use the public UUID, independent of insertion order.
                let identity = match self.id {
                    ObjectId::Integer(id) => {
                        serde_json::to_vec(&(self.resource, id.get(), self.action, version))?
                    }
                    ObjectId::Uuid(id) => {
                        serde_json::to_vec(&(self.resource, id.to_string(), self.action, version))?
                    }
                };
                insert = insert.bind(Sha256::digest(identity).as_slice());
            }
            if insert.execute(conn).await?.rows_affected() != 1 {
                return Err(Error::Storage);
            }
        }
        Ok(())
    }
}

/// Audit metadata for a successful change. Original field values are
/// deliberately absent, including old values of subsequently hidden fields.
#[derive(Debug, Clone, Serialize)]
pub struct AuditEntry {
    pub request_id: String,
    pub actor_id: String,
    pub scope: AuditScope,
    pub action: String,
    pub fields: Vec<String>,
    pub version: Option<i64>,
    pub created_at: i64,
}
pub(crate) async fn history(
    pool: &Pool,
    resource: &str,
    id: ObjectId,
    track_scope: bool,
    auth: Option<&crate::auth::Auth>,
) -> Result<Vec<AuditEntry>> {
    let mut conn = pool.acquire().await?;
    Ok(history_on(&mut conn, resource, id, track_scope, None, auth)
        .await?
        .entries)
}

pub(crate) struct HistoryPage {
    pub include_names: bool,
    pub scope: AuditScope,
    pub number: u32,
    pub size: u32,
}

#[derive(Default)]
pub(crate) struct HistoryRows {
    pub entries: Vec<AuditEntry>,
    pub names: Vec<Option<String>>,
}

pub(crate) async fn history_on(
    conn: &mut Conn,
    resource: &str,
    id: ObjectId,
    track_scope: bool,
    page: Option<HistoryPage>,
    auth: Option<&crate::auth::Auth>,
) -> Result<HistoryRows> {
    let Some(id) = target::lookup(conn, id).await? else {
        return Ok(HistoryRows::default());
    };
    let (scope, join) = if track_scope {
        (
            "s.audit_id, s.root_table, s.organization_key",
            "LEFT JOIN nuages_audit_scope AS s ON s.audit_id=a.id",
        )
    } else {
        ("NULL, NULL, NULL", "")
    };
    // Operator lookups retain the whole chronological record. Admin pages
    // only show events attributed to the currently verified scope.
    let (predicate, order) = match page.as_ref().map(|p| &p.scope) {
        None => ("", " ORDER BY a.id"),
        Some(AuditScope::Organization { .. }) if track_scope => (
            " AND s.root_table=? AND s.organization_key=?",
            " ORDER BY a.id DESC LIMIT ? OFFSET ?",
        ),
        Some(AuditScope::Unscoped) if track_scope => (
            " AND s.audit_id IS NOT NULL AND s.root_table IS NULL",
            " ORDER BY a.id DESC LIMIT ? OFFSET ?",
        ),
        Some(AuditScope::Legacy) if !track_scope => ("", " ORDER BY a.id DESC LIMIT ? OFFSET ?"),
        _ => return Err(Error::Forbidden),
    };
    // Only an explicitly opted-in admin needs live names. Join on the
    // internal principal, then map identifiers to the public identity below.
    let include_names = page.as_ref().is_some_and(|p| p.include_names);
    let (name, accounts) = if include_names {
        let table = auth.ok_or(Error::Internal)?.principal_sql_name();
        (
            "u.username",
            format!("LEFT JOIN {table} AS u ON u.id=a.actor_id"),
        )
    } else {
        ("NULL", String::new())
    };
    let mut query = db::query_as::<(
        String, i64, String, String, Option<i64>, i64, Option<i64>, Option<String>, Option<String>, Option<String>,
    )>(format!(
        "SELECT a.request_id, a.actor_id, a.action, a.changed_fields, a.version, a.created_at, {scope}, {name}
         FROM nuages_audit AS a {join} {accounts} WHERE a.resource=? AND a.object_id=?{predicate}{order}"
    )).bind(resource).bind(id);
    if let Some(page) = page {
        if let AuditScope::Organization { table, key } = page.scope {
            query = query.bind(table).bind(key.to_string());
        }
        let offset = i64::from(page.number.checked_sub(1).ok_or(Error::Invalid("page"))?)
            .checked_mul(i64::from(page.size))
            .ok_or(Error::Invalid("page"))?;
        query = query.bind(i64::from(page.size) + 1).bind(offset);
    }
    let rows = query.fetch_all(&mut *conn).await?;
    let mut names = Vec::new();
    let mut entries = rows
        .into_iter()
        .map(
            |(request_id, actor, action, fields, version, created_at, context, root, key, name)| {
                if include_names {
                    names.push(name);
                }
                Ok(AuditEntry {
                    request_id,
                    actor_id: actor.to_string(),
                    scope: AuditScope::read(context, root, key)?,
                    action,
                    fields: serde_json::from_str(&fields)?,
                    version,
                    created_at,
                })
            },
        )
        .collect::<Result<Vec<_>>>()?;
    if let Some(auth) = auth {
        auth.public_audit_actors(conn, &mut entries).await?;
    }
    Ok(HistoryRows { entries, names })
}

/// An operator's own changes in the current directory. Select no object or
/// account identifiers, field names, request IDs or current model values.
/// Reference the ledger alone so deletes stay visible after the row is gone.
pub(crate) async fn recent_actions(
    pool: &Pool,
    actor: i64,
    scope: AuditScope,
    resources: impl ExactSizeIterator<Item = &'static str>,
) -> Result<Vec<(String, String, i64)>> {
    if resources.len() == 0 {
        return Ok(vec![]);
    }
    let mut query = db::query("SELECT a.resource,a.action,a.created_at FROM nuages_audit AS a");
    if scope != AuditScope::Legacy {
        // With tracking enabled, a missing companion is legacy data, never
        // evidence that this event belongs to an unscoped directory.
        query.push(" JOIN nuages_audit_scope AS s ON s.audit_id=a.id");
    }
    query.push(" WHERE a.actor_id=").push_bind(actor);
    match scope {
        AuditScope::Organization { table, key } => {
            query
                .push(" AND s.root_table=")
                .push_bind(table)
                .push(" AND s.organization_key=")
                .push_bind(key.to_string());
        }
        AuditScope::Unscoped => {
            query.push(" AND s.root_table IS NULL AND s.organization_key IS NULL");
        }
        AuditScope::Legacy => {}
    }
    query.push(" AND a.resource IN (");
    for (index, name) in resources.enumerate() {
        if index != 0 {
            query.push(",");
        }
        query.push_bind(name);
    }
    // The most recent ten are a display window, never a retention limit.
    query.push(") ORDER BY a.id DESC LIMIT 10");
    Ok(query
        .scalar::<(String, String, i64)>()
        .fetch_all(pool)
        .await?)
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
pub struct Jobs(pub(crate) Pool);

impl Jobs {
    /// Deliver one pending notice. The worker and receipt share a short SQLite
    /// transaction. A remote sink would have to deduplicate using the event id.
    pub async fn deliver_one(&self) -> Result<bool> {
        // The usual idle poll is a read. Only reserve the SQLite writer
        // when a notice may be due, then choose it again under the lock.
        let dialect = self.0.dialect();
        let now = dialect.now();
        let pending: bool = db::query_scalar(format!(
            "SELECT EXISTS(SELECT 1 FROM nuages_outbox
             WHERE delivered_at IS NULL AND ready_at <= {now})"
        ))
        .fetch_one(&self.0)
        .await?;
        if !pending {
            return Ok(false);
        }
        let mut tx = self.0.begin_write().await?;
        let lock = match dialect {
            Dialect::Sqlite => "",
            Dialect::MySql | Dialect::Postgres => " FOR UPDATE SKIP LOCKED",
        };
        let next = db::query_as::<(i64, i64)>(format!(
            "SELECT id, attempts FROM nuages_outbox WHERE delivered_at IS NULL
             AND ready_at <= {now} ORDER BY ready_at, id LIMIT 1{lock}"
        ))
        .fetch_optional(&mut *tx)
        .await?;
        let Some((id, attempts)) = next else {
            tx.rollback().await?;
            return Ok(false);
        };
        let receipt = db::query(match dialect{
            Dialect::MySql=>"INSERT INTO nuages_notification(event_id) VALUES(?) ON DUPLICATE KEY UPDATE event_id=event_id",
            _=>"INSERT INTO nuages_notification(event_id) VALUES(?) ON CONFLICT(event_id) DO NOTHING",
        })
        .bind(id)
        .execute(&mut *tx)
        .await;
        match receipt {
            Ok(_) => {
                db::query(format!(
                    "UPDATE nuages_outbox SET delivered_at={now} WHERE id=?"
                ))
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
                db::query(format!(
                    "UPDATE nuages_outbox SET ready_at={now}+?,attempts=attempts+1
                             WHERE id=? AND delivered_at IS NULL AND attempts=?"
                ))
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
        let rows = db::query_as::<(i64, String, i64, String, i64)>(
            "SELECT o.id,o.resource,o.object_id,o.action,o.version FROM nuages_outbox o
             JOIN nuages_notification n ON n.event_id=o.id ORDER BY n.delivered_at,o.id",
        )
        .fetch_all(&self.0)
        .await?;
        let uuids = target::restore(&self.0, rows.iter().map(|row| row.2)).await?;
        rows.into_iter()
            .map(|(event_id, resource, id, action, version)| {
                let object_id = if id > 0 {
                    id.to_string()
                } else {
                    uuids.get(&id).ok_or(Error::Storage)?.to_string()
                };
                Ok(Notification {
                    event_id,
                    resource,
                    object_id,
                    action,
                    version,
                })
            })
            .collect()
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn uuid_audits_and_notices_survive_deletion_without_exposing_storage_ids() -> Result<()> {
        let sqlite = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await?;
        for schema in [AUDIT_SCHEMA, JOB_SCHEMA, UUID_SCHEMA] {
            sqlx::raw_sql(schema).execute(&sqlite).await?;
        }
        let pool: Pool = sqlite.clone().into();
        let jobs = Jobs(pool.clone());
        let integer = "1".parse::<ObjectId>()?;
        let uuid = "2434186b-d468-47a6-b9cd-ef162a918a98".parse::<ObjectId>()?;
        let event = |id, action: &'static str, revision| Event {
            request_id: "request",
            actor: 7,
            resource: "items",
            id,
            action,
            fields: &[],
            revision: Some(revision),
        };

        assert!(history(&pool, "items", uuid, false, None).await?.is_empty());
        let mut tx = pool.begin_write().await?;
        event(uuid, "create", 1)
            .record(&mut tx, false, false, AuditScope::Legacy)
            .await?;
        assert!(target::lookup(&mut tx, uuid).await?.is_none());
        event(uuid, "create", 1)
            .record(&mut tx, true, true, AuditScope::Legacy)
            .await?;
        tx.rollback().await?;
        assert!(history(&pool, "items", uuid, false, None).await?.is_empty());
        assert!(!jobs.deliver_one().await?);

        let mut tx = pool.begin_write().await?;
        assert!(target::lookup(&mut tx, uuid).await?.is_none());
        for id in [uuid, integer] {
            event(id, "create", 1)
                .record(&mut tx, true, true, AuditScope::Legacy)
                .await?;
        }
        event(uuid, "delete", 2)
            .record(&mut tx, true, true, AuditScope::Legacy)
            .await?;
        tx.commit().await?;
        let records = history(&pool, "items", uuid, false, None).await?;
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].action, "delete");
        assert_eq!(
            history(&pool, "items", integer, false, None).await?.len(),
            1
        );
        assert!(history(&pool, "other", uuid, false, None).await?.is_empty());
        for _ in 0..3 {
            assert!(jobs.deliver_one().await?);
        }
        assert!(!jobs.deliver_one().await?);
        let ids: Vec<_> = jobs
            .notifications()
            .await?
            .into_iter()
            .map(|n| n.object_id)
            .collect();
        assert_eq!(
            ids,
            [uuid.to_string(), integer.to_string(), uuid.to_string()]
        );

        // A damaged ledger must fail closed instead of reporting a different
        // object or returning the private token as a public identifier.
        sqlx::query("DELETE FROM nuages_uuid_target")
            .execute(&sqlite)
            .await?;
        assert!(matches!(jobs.notifications().await, Err(Error::Storage)));
        Ok(())
    }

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
        let jobs = Jobs(pool.clone().into());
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
        let jobs = Jobs(pool.clone().into());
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
