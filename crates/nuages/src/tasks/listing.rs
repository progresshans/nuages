//! Read-only operator queries. Payloads stay in the database even for
//! request correlation. Inspection never runs handlers or claims work.
use super::{State, Tasks, queue::first_second};
use crate::{
    Error, Result, UtcDateTime, UuidKey,
    data::CursorPage,
    db::{self, Dialect, Row},
};
use serde::Serialize;

/// A trusted operator's view of a task without its input, account or organization.
/// Timestamps are Unix seconds. Recheck the generation before taking an action.
#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct TaskSummary {
    pub id: String,
    pub name: String,
    pub version: u32,
    pub request_id: Option<String>,
    pub state: State,
    pub attempts: u32,
    pub generation: i64,
    pub ready_at: i64,
    pub created_at: i64,
}

impl Serialize for State {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.label())
    }
}

impl TaskSummary {
    pub(super) fn decode(row: &Row, route: &str, request_id: Option<String>) -> Result<Self> {
        let (name, version, _): (String, u32, bool) = serde_json::from_str(route)?;
        Ok(Self {
            id: row.try_get("id")?,
            name,
            version,
            request_id,
            state: State::decode(&row.try_get::<String>("status")?)?,
            attempts: row
                .try_get::<i64>("attempts")?
                .try_into()
                .map_err(|_| Error::Storage)?,
            generation: row.try_get("generation")?,
            ready_at: row.try_get("ready_at")?,
            created_at: row.try_get("created_at")?,
        })
    }

    fn read(row: Row) -> Result<Self> {
        let request_id = row.try_get::<Option<String>>("request_id")?;
        if request_id.as_deref().is_some_and(|id| !valid_request(id)) {
            return Err(Error::Storage);
        }
        Self::decode(&row, &row.try_get::<String>("route")?, request_id)
    }
}

fn valid_request(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Combine filters with AND. Time bounds refer to task creation, not readiness
/// or the latest state change. Use [Tasks::page] to execute the query.
#[derive(Clone, Copy, Default)]
pub struct TaskQuery<'a> {
    pub(super) state: Option<State>,
    pub(super) since: Option<UtcDateTime>,
    pub(super) until: Option<UtcDateTime>,
    pub(super) request_id: Option<&'a str>,
    pub(super) after: Option<&'a str>,
}

impl<'a> TaskQuery<'a> {
    pub fn state(mut self, state: State) -> Self {
        self.state = Some(state);
        self
    }

    /// Include tasks created at or after this instant.
    pub fn since(mut self, start: UtcDateTime) -> Self {
        self.since = Some(start);
        self
    }

    /// Exclude tasks created at or after this instant.
    pub fn until(mut self, end: UtcDateTime) -> Self {
        self.until = Some(end);
        self
    }

    /// Match the request that first enqueued the work, including after retries.
    pub fn request_id(mut self, id: &'a str) -> Self {
        self.request_id = Some(id);
        self
    }

    /// Continue from the previous page's next position using the same filters.
    pub fn after(mut self, cursor: &'a str) -> Self {
        self.after = Some(cursor);
        self
    }

    // These are local operator positions, not public or authenticated tokens.
    // Include the filter values to reject accidental reuse on another search.
    fn cursor(&self, at: i64, id: &str) -> String {
        let bound =
            |value: Option<UtcDateTime>| value.map(|v| v.raw().to_string()).unwrap_or_default();
        format!(
            "{at}:{id}:{}:{}:{}:{}",
            self.state.map_or("", State::label),
            bound(self.since),
            bound(self.until),
            self.request_id.unwrap_or_default()
        )
    }

    pub(super) fn position(&self) -> Result<Option<(i64, &'a str)>> {
        if self.request_id.is_some_and(|id| !valid_request(id)) {
            return Err(Error::Invalid("task request ID"));
        }
        if self
            .since
            .zip(self.until)
            .is_some_and(|(start, end)| start >= end)
        {
            return Err(Error::Invalid("task creation range"));
        }
        let Some(cursor) = self.after else {
            return Ok(None);
        };
        let invalid = || Error::Invalid("task cursor");
        let mut parts = cursor.split(':');
        let at = parts
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(invalid)?;
        let id = parts.next().ok_or_else(invalid)?;
        if id.parse::<UuidKey<()>>().is_err() || self.cursor(at, id) != cursor {
            return Err(invalid());
        }
        Ok(Some((at, id)))
    }
}

// Every version stores this scalar under the same request envelope. Older
// producers continue to work without a second write or a payload backfill.
fn correlation(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Sqlite => "json_extract(payload, '$.request.request_id')",
        Dialect::Postgres => "payload::json -> 'request' ->> 'request_id'",
        Dialect::MySql => "JSON_UNQUOTE(JSON_EXTRACT(payload, '$.request.request_id'))",
    }
}

fn summaries(dialect: Dialect) -> db::Statement {
    let request = correlation(dialect);
    db::query(format!(
        "SELECT id, route, status, attempts, generation, ready_at, created_at,
         {request} AS request_id FROM nuages_task"
    ))
}

impl Tasks {
    // The original JSON Lines command reads a single result set even when
    // producers keep adding work. Stream it without loading all inputs.
    pub(super) async fn visit_summaries(
        &self,
        mut emit: impl FnMut(TaskSummary) -> Result<()>,
    ) -> Result<()> {
        let mut conn = self.0.pool.acquire().await?;
        let mut sql = summaries(conn.dialect());
        sql.push(" ORDER BY created_at,id");
        sql.stream(&mut conn, TaskSummary::read, |record| {
            std::future::ready(emit(record))
        })
        .await?;
        Ok(())
    }

    /// Inspect a database-wide page in ascending (created_at, id) order.
    /// Includes unregistered input versions. Each page observes current states.
    /// Keep this capability and its unsigned cursor in the trusted operator CLI.
    pub async fn page(&self, query: TaskQuery<'_>, size: u32) -> Result<CursorPage<TaskSummary>> {
        if size == 0 {
            return Err(Error::Invalid("task page size"));
        }
        let after = query.position()?;
        if !self.0.tasks.enabled() {
            return Ok(CursorPage {
                items: vec![],
                next: None,
            });
        }
        let dialect = self.0.pool.dialect();
        let mut sql = summaries(dialect);
        sql.push(" WHERE 1=1");
        if let Some(state) = query.state {
            sql.push(" AND status=").push_bind(state.label());
        }
        if let Some(start) = query.since {
            sql.push(" AND created_at>=").push_bind(first_second(start));
        }
        if let Some(end) = query.until {
            sql.push(" AND created_at<").push_bind(first_second(end));
        }
        if let Some(id) = query.request_id {
            sql.push(" AND ")
                .push(correlation(dialect))
                .push("=")
                .push_bind(id);
        }
        if let Some((at, id)) = after {
            sql.push(" AND (created_at > ")
                .push_bind(at)
                .push(" OR (created_at = ")
                .push_bind(at)
                .push(" AND id > ")
                .push_bind(id)
                .push("))");
        }
        sql.push(" ORDER BY created_at,id LIMIT ")
            .push_bind(i64::from(size) + 1);
        let rows = sql.fetch_all(&self.0.pool).await?;
        let more = rows.len() > size as usize;
        let items = rows
            .into_iter()
            .take(size as usize)
            .map(TaskSummary::read)
            .collect::<Result<Vec<_>>>()?;
        let next = items
            .last()
            .filter(|_| more)
            .map(|r| query.cursor(r.created_at, &r.id));
        Ok(CursorPage { items, next })
    }
}
