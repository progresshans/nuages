use super::{Envelope, Registry, Request, Task, TaskInput, TaskKey, TaskSummary, Tasks};
use crate::{
    Error, Result, UtcDateTime, UuidKey,
    auth::Actor,
    data::{Model, Transaction},
    db::{self, Conn, Dialect, Pool, Row},
};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Done,
    Stopped,
    Unknown,
}

impl State {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Stopped => "stopped",
            Self::Unknown => "unknown",
        }
    }

    pub(super) fn decode(value: &str) -> Result<Self> {
        Ok(match value {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "done" => Self::Done,
            "stopped" => Self::Stopped,
            "unknown" => Self::Unknown,
            _ => return Err(Error::Storage),
        })
    }
}

/// Database-wide counts across all versions, including work this process
/// cannot currently handle. Sampling never claims tasks or reads payloads.
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
#[non_exhaustive]
pub struct Backlog {
    /// Includes future jobs. See `due` for those eligible to run now.
    pub queued: u64,
    pub due: u64,
    /// Age since eligibility of the earliest due job, in database seconds.
    pub oldest_due_secs: Option<u64>,
    pub running: u64,
    /// Subset of `running` whose claim has expired.
    pub expired: u64,
    pub stopped: u64,
    pub unknown: u64,
}

/// Match the stable task ID against the provider's delivery records first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Delivered,
    /// Move to Stopped. An explicit replay is still required.
    NotDelivered,
}

/// An operator snapshot. Changes require the exact generation inspected, even
/// if the task has since returned to the same state. Times are Unix seconds.
#[derive(Debug)]
pub struct TaskRecord {
    pub id: String,
    pub name: String,
    pub version: u32,
    pub input: TaskInput,
    pub request_id: Option<String>,
    pub state: State,
    pub attempts: u32,
    pub created_at: i64,
    /// Eligibility for a queued task, claim expiry for a running task.
    pub ready_at: i64,
    pub(super) generation: i64,
}

#[derive(Debug)]
pub struct Transition {
    pub state: State,
    /// A framework reason code, never application or provider error text.
    pub reason: String,
    pub changed_at: i64,
}

pub(super) struct Entry {
    pub record: TaskRecord,
    pub route: String,
    pub request: Option<Request>,
}

const SELECT: &str = "SELECT id, route, payload, status, attempts, generation, ready_at, created_at FROM nuages_task";

impl Entry {
    fn decode(row: Row) -> Result<Self> {
        let route: String = row.try_get("route")?;
        let Envelope { input, request } = serde_json::from_str(&row.try_get::<String>("payload")?)?;
        let summary =
            TaskSummary::decode(&row, &route, request.as_ref().map(|r| r.request_id.clone()))?;
        let record = TaskRecord {
            id: summary.id,
            name: summary.name,
            version: summary.version,
            input,
            request_id: summary.request_id,
            state: summary.state,
            attempts: summary.attempts,
            generation: summary.generation,
            ready_at: summary.ready_at,
            created_at: summary.created_at,
        };
        Ok(Self {
            record,
            route,
            request,
        })
    }
}

impl Registry {
    pub(crate) async fn enqueue<M: Model>(
        &self,
        tx: &mut Transaction,
        key: TaskKey,
        actor: &Actor,
        request_id: &str,
        input: TaskInput,
    ) -> Result<String> {
        let request = Request {
            actor: actor.id,
            request_id: request_id.into(),
            table: M::TABLE.into(),
            organization: tx.organization().map(|(table, id)| (table.into(), id)),
        };
        let payload = Envelope {
            input,
            request: Some(request),
        };
        self.handler(key)?
            .insert(tx.connection_mut(), payload)
            .await
    }

    // The idle probe never acquires SQLite's writer. A generation-checked
    // update wins the claim if several workers select the same entry.
    pub(super) async fn due(&self, pool: &Pool) -> Result<Option<Entry>> {
        if !self.enabled() {
            return Ok(None);
        }
        let now = pool.dialect().now();
        let mut query = db::query(format!(
            "{SELECT} WHERE status IN ('queued','running') AND ready_at <= {now} AND route IN ("
        ));
        for (index, task) in self.handlers.values().enumerate() {
            if index != 0 {
                query.push(",");
            }
            query.push_bind(task.route()?);
        }
        query.push(") ORDER BY ready_at,id LIMIT 1");
        query
            .fetch_optional(pool)
            .await?
            .map(Entry::decode)
            .transpose()
    }
}

// The database compares whole Unix seconds. Round up to the first
// representable second at or after this instant, including before 1970.
pub(super) fn first_second(at: UtcDateTime) -> i64 {
    let micros = at.raw();
    micros.div_euclid(1_000_000) + i64::from(micros.rem_euclid(1_000_000) != 0)
}

impl TaskInput {
    fn earliest(&self) -> Option<i64> {
        let Self::Job {
            not_before: Some(at),
            ..
        } = self
        else {
            return None;
        };
        Some(first_second(*at))
    }
}

impl Task {
    pub(super) async fn insert(&self, conn: &mut Conn, payload: Envelope) -> Result<String> {
        // A different request or handler version must not duplicate an
        // already recorded fact. Check the principal and binding as well
        // before allowing the caller to reuse the original receipt.
        let identity = match &payload.input {
            TaskInput::Job { reference, .. } => {
                serde_json::to_vec(&("job", self.key.name, reference))?
            }
            TaskInput::Schedule { name, date, .. } => {
                serde_json::to_vec(&("schedule", name, date))?
            }
            input => serde_json::to_vec(&(self.key.name, input))?,
        };
        let event_key = Sha256::digest(identity);
        let dialect = conn.dialect();
        let now = dialect.now();
        let conflict = match dialect {
            Dialect::MySql => "ON DUPLICATE KEY UPDATE event_key=event_key",
            _ => "ON CONFLICT(event_key) DO NOTHING",
        };
        let id = UuidKey::<()>::new_v4()?.to_string();
        db::query(format!(
            "INSERT INTO nuages_task(id,event_key,route,payload,status,ready_at,created_at)
             VALUES(?,?,?,?,'queued',COALESCE(?,{now}),{now}) {conflict}"
        ))
        .bind(&id)
        .bind(event_key.as_slice())
        .bind(self.route()?)
        .bind(serde_json::to_string(&payload)?)
        .bind(payload.input.earliest())
        .execute(&mut *conn)
        .await?;
        let (saved, original) = db::query_as::<(String, String)>(format!(
            "SELECT id,payload FROM nuages_task WHERE event_key=?{}",
            dialect.for_update()
        ))
        .bind(event_key.as_slice())
        .fetch_one(&mut *conn)
        .await?;
        if saved == id {
            append(conn, &id, 0, State::Queued, "enqueued").await?;
        } else {
            let previous: Envelope = serde_json::from_str(&original)?;
            let source = |r: Request| (r.actor, r.table, r.organization);
            if previous.input != payload.input
                || previous.request.map(source) != payload.request.map(source)
            {
                return Err(Error::Conflict("task_identity_conflict"));
            }
        }
        Ok(saved)
    }
}

async fn append(
    conn: &mut Conn,
    id: &str,
    generation: i64,
    state: State,
    reason: &str,
) -> Result<()> {
    let now = conn.dialect().now();
    let saved = db::query(format!(
        "INSERT INTO nuages_task_history(task_id,generation,status,reason,changed_at)
         VALUES(?,?,?,?,{now})"
    ))
    .bind(id)
    .bind(generation)
    .bind(state.label())
    .bind(reason)
    .execute(conn)
    .await?;
    if saved.rows_affected() != 1 {
        return Err(Error::Storage);
    }
    Ok(())
}

impl Tasks {
    /// Queue a trusted, model-independent job. The stable business reference
    /// must not contain user input, credentials or a serialized request.
    /// When part of a business write use [crate::Command::enqueue] instead.
    pub async fn enqueue(&self, key: TaskKey, reference: &str) -> Result<String> {
        self.submit(key, reference, None).await
    }

    /// Queue a one-off job for an absolute time. Concurrent duplicates
    /// return the original receipt. Reusing the same reference with a
    /// different time conflicts; use a fresh reference for a new occurrence.
    pub async fn enqueue_at(
        &self,
        key: TaskKey,
        reference: &str,
        at: UtcDateTime,
    ) -> Result<String> {
        self.submit(key, reference, Some(at)).await
    }

    async fn submit(
        &self,
        key: TaskKey,
        reference: &str,
        not_before: Option<UtcDateTime>,
    ) -> Result<String> {
        if self.0.metrics.draining() {
            return Err(Error::Unavailable);
        }
        if reference.is_empty()
            || reference.trim() != reference
            || reference.chars().any(char::is_control)
        {
            return Err(Error::Invalid("job reference"));
        }
        let task = self.0.tasks.handler(key)?;
        let mut tx = self.0.pool.begin_write().await?;
        let input = TaskInput::Job {
            reference: reference.to_owned(),
            not_before,
        };
        let id = task
            .insert(
                &mut tx,
                Envelope {
                    input,
                    request: None,
                },
            )
            .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(id)
    }

    /// Sample the shared queue at one database instant. Returns zero counts
    /// when tasks are disabled. A database failure remains an error.
    pub async fn backlog(&self) -> Result<Backlog> {
        let mut backlog = Backlog::default();
        if !self.0.tasks.enabled() {
            return Ok(backlog);
        }
        // One row per outstanding state. The clock is sampled once even
        // on databases whose wall-clock function can change within a query.
        let now = self.0.pool.dialect().now();
        let rows = db::query_as::<(String, i64, i64, i64, i64)>(format!(
            "SELECT status, COUNT(*), COUNT(CASE WHEN ready_at <= stamp.epoch_sec THEN 1 END),
                    MIN(ready_at), stamp.epoch_sec
             FROM nuages_task CROSS JOIN (SELECT {now} AS epoch_sec) AS stamp
             WHERE status IN ('queued', 'running', 'stopped', 'unknown')
             GROUP BY status, stamp.epoch_sec"
        ))
        .fetch_all(&self.0.pool)
        .await?;
        for (status, count, due, first, at) in rows {
            let count = u64::try_from(count).map_err(|_| Error::Storage)?;
            let due = u64::try_from(due).map_err(|_| Error::Storage)?;
            match State::decode(&status)? {
                State::Queued => {
                    backlog.queued = count;
                    backlog.due = due;
                    if due > 0 {
                        backlog.oldest_due_secs = Some(at.abs_diff(first));
                    }
                }
                State::Running => {
                    backlog.running = count;
                    backlog.expired = due;
                }
                State::Stopped => backlog.stopped = count,
                State::Unknown => backlog.unknown = count,
                State::Done => return Err(Error::Storage),
            }
        }
        Ok(backlog)
    }

    /// List all task states, including earlier input versions without a
    /// current worker. Includes the full task inputs. Use [Self::page]
    /// for bounded operator reads without inputs.
    pub async fn list(&self) -> Result<Vec<TaskRecord>> {
        if !self.0.tasks.enabled() {
            return Ok(Vec::new());
        }
        db::query(format!("{SELECT} ORDER BY created_at,id"))
            .fetch_all(&self.0.pool)
            .await?
            .into_iter()
            .map(|row| Entry::decode(row).map(|entry| entry.record))
            .collect()
    }

    pub async fn get(&self, id: &str) -> Result<TaskRecord> {
        if !self.0.tasks.enabled() {
            return Err(Error::NotFound);
        }
        Ok(Entry::decode(
            db::query(format!("{SELECT} WHERE id=?"))
                .bind(id)
                .fetch_one(&self.0.pool)
                .await?,
        )?
        .record)
    }

    pub async fn history(&self, id: &str) -> Result<Vec<Transition>> {
        if !self.0.tasks.enabled() {
            return Ok(Vec::new());
        }
        db::query_as::<(String, String, i64)>(
            "SELECT status,reason,changed_at FROM nuages_task_history WHERE task_id=? ORDER BY generation"
        ).bind(id).fetch_all(&self.0.pool).await?.into_iter()
            .map(|(state, reason, changed_at)| Ok(Transition { state: State::decode(&state)?, reason, changed_at }))
            .collect()
    }

    /// Withdraw queued work only. A running external call cannot be unsent.
    pub async fn stop(&self, record: &TaskRecord) -> Result<()> {
        self.change(
            record,
            State::Queued,
            State::Stopped,
            record.attempts,
            0,
            "operator_stop",
        )
        .await
    }

    /// Start a fresh attempt budget without changing the original event ID.
    pub async fn replay(&self, record: &TaskRecord) -> Result<()> {
        self.change(
            record,
            State::Stopped,
            State::Queued,
            0,
            0,
            "operator_replay",
        )
        .await
    }

    /// Confirm an ambiguous outcome after inspecting the provider's receipt.
    pub async fn resolve(&self, record: &TaskRecord, verified: Resolution) -> Result<()> {
        let (next, reason) = match verified {
            Resolution::Delivered => (State::Done, "confirmed_delivery"),
            Resolution::NotDelivered => (State::Stopped, "confirmed_failure"),
        };
        self.change(record, State::Unknown, next, record.attempts, 0, reason)
            .await
    }

    pub(super) async fn change(
        &self,
        record: &TaskRecord,
        expected: State,
        next: State,
        attempts: u32,
        delay: i64,
        reason: &'static str,
    ) -> Result<()> {
        if record.state != expected {
            return Err(Error::Conflict("task_state"));
        }
        let generation = record.generation.checked_add(1).ok_or(Error::Storage)?;
        let mut tx = self.0.pool.begin_write().await?;
        if next == State::Running && self.0.metrics.draining() {
            tx.rollback().await?;
            return Err(Error::Unavailable);
        }
        let now = tx.dialect().now();
        let mut ready = format!("{now}+?");
        if next == State::Queued
            && let Some(at) = record.input.earliest()
        {
            let later = if tx.dialect() == Dialect::Sqlite {
                "MAX"
            } else {
                "GREATEST"
            };
            ready = format!("{later}({ready},{at})");
        }
        let saved = db::query(format!(
            "UPDATE nuages_task SET generation=?,status=?,attempts=?,ready_at={ready}
             WHERE id=? AND generation=? AND status=?"
        ))
        .bind(generation)
        .bind(next.label())
        .bind(i64::from(attempts))
        .bind(delay)
        .bind(&record.id)
        .bind(record.generation)
        .bind(expected.label())
        .execute(&mut tx)
        .await?;
        if saved.rows_affected() != 1 {
            tx.rollback().await?;
            return Err(Error::StaleVersion);
        }
        append(&mut tx, &record.id, generation, next, reason).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(())
    }
}
