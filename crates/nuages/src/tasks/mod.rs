//! Durable work in the application database. A task carries identifiers, never
//! a copy of a request, an email body, a credential or a grant of authority.
//! Use [crate::data::Transaction::after_commit] for disposable local callbacks.
mod cli;
mod context;
mod listing;
mod queue;
mod schedule;
#[cfg(all(test, feature = "sqlite"))]
mod tests;
mod worker;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use crate::{App, Application, Date, Error, ObjectId, Result, UtcDateTime, app::Runtime};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

pub(crate) use cli::{LIST_HELP, TaskCommand};
pub(crate) use context::ResourceReader;
pub use context::TaskContext;
pub use listing::{TaskQuery, TaskSummary};
pub use queue::{Backlog, Resolution, State, TaskRecord, Transition};
pub use schedule::{Missed, Schedule};

pub(crate) const SCHEMA: &str = include_str!("schema.sql");

/// Increment the input version when changing how a handler interprets its
/// inputs. Keep both handlers installed while draining an earlier version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TaskKey {
    pub name: &'static str,
    pub version: u32,
}

impl TaskKey {
    pub const fn new(name: &'static str, version: u32) -> Self {
        Self { name, version }
    }
}

/// The overall attempt budget includes the first call. Delays double on
/// each retry up to the ceiling. Delays use the database's whole-second clock.
#[derive(Clone, Copy, Debug)]
pub struct Retry {
    attempts: u32,
    first: Duration,
    ceiling: Duration,
}

impl Retry {
    /// Compatibility spelling of [Self::max_attempts].
    pub const fn new(attempts: u32, first: Duration, ceiling: Duration) -> Self {
        Self::max_attempts(attempts, first, ceiling)
    }

    /// Total delivery attempts, including the first. For example, two
    /// permits at most one retry. Registration validates the budget and delays.
    pub const fn max_attempts(attempts: u32, first: Duration, ceiling: Duration) -> Self {
        Self {
            attempts,
            first,
            ceiling,
        }
    }

    fn delay(&self, attempts: u32) -> Option<i64> {
        if attempts >= self.attempts {
            return None;
        }
        let delay = self
            .first
            .as_secs()
            .saturating_mul(
                1_u64
                    .checked_shl(attempts.saturating_sub(1))
                    .unwrap_or(u64::MAX),
            )
            .min(self.ceiling.as_secs());
        Some(delay as i64)
    }
}

/// A handler must only request a retry after a known failure. Use Unknown if
/// the provider may have accepted the operation, even for an idempotent task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Retry,
    Stop,
    Unknown,
}

/// Registered handler. The timeout also bounds a crashed worker's claim.
/// It defaults to five minutes and can be adjusted per task with [Self::timeout].
pub struct Task {
    key: TaskKey,
    retry: Retry,
    external: bool,
    timeout: Duration,
    handler: Box<dyn Fn(TaskContext) -> BoxFuture<'static, Outcome> + Send + Sync>,
}

impl Task {
    /// A timeout, panic or interrupted delivery needs explicit reconciliation.
    pub fn external<F, Fut>(key: TaskKey, retry: Retry, handler: F) -> Self
    where
        F: Fn(TaskContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Outcome> + Send + 'static,
    {
        Self {
            key,
            retry,
            external: true,
            timeout: Duration::from_secs(300),
            handler: Box::new(move |ctx| Box::pin(handler(ctx))),
        }
    }

    /// Only for effects that the handler can safely perform again with the
    /// same [TaskContext::id], including after a process crash.
    pub fn idempotent<F, Fut>(key: TaskKey, retry: Retry, handler: F) -> Self
    where
        F: Fn(TaskContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Outcome> + Send + 'static,
    {
        Self {
            external: false,
            ..Self::external(key, retry, handler)
        }
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    // The worker matches exactly the input version *and* recovery contract.
    // An older worker must leave a new or incompatible row unclaimed.
    fn route(&self) -> Result<String> {
        Ok(serde_json::to_string(&(
            self.key.name,
            self.key.version,
            self.external,
        ))?)
    }

    fn validate(&self) -> Result<()> {
        let Retry {
            attempts,
            first,
            ceiling,
        } = self.retry;
        let valid_duration = |d: Duration| {
            !d.is_zero()
                && d.subsec_nanos() == 0
                && d.as_secs() <= (UtcDateTime::MAX_RAW / 1_000_000) as u64
        };
        if !valid_name(self.key.name)
            || self.key.version == 0
            || attempts == 0
            || !valid_duration(first)
            || !valid_duration(ceiling)
            || first > ceiling
            || !valid_duration(self.timeout)
        {
            return Err(Error::Schema("a task needs a name, positive version and attempts, and positive whole-second delays and timeout".into()));
        }
        Ok(())
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The immutable fact that caused this work. A request id and authenticated
/// organization are available separately through [TaskContext].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskInput {
    /// An application-owned identifier, not an authorization grant.
    Job {
        reference: String,
        not_before: Option<UtcDateTime>,
    },
    Resource {
        resource: String,
        action: String,
        object: ObjectId,
        revision: i64,
    },
    Command {
        model: String,
        object: ObjectId,
        revision: i64,
    },
    Schedule {
        name: String,
        date: Date,
        due: UtcDateTime,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    actor: i64,
    request_id: String,
    table: String,
    organization: Option<(String, ObjectId)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    input: TaskInput,
    request: Option<Request>,
}

#[derive(Default)]
pub(crate) struct Registry {
    pub(crate) resources: BTreeMap<&'static str, Arc<dyn ResourceReader>>,
    handlers: BTreeMap<TaskKey, Task>,
    schedules: BTreeMap<&'static str, Schedule>,
}

impl Registry {
    pub(crate) fn enabled(&self) -> bool {
        !self.handlers.is_empty()
    }

    fn handler(&self, key: TaskKey) -> Result<&Task> {
        self.handlers.get(&key).ok_or_else(|| {
            Error::Schema(format!(
                "unregistered task {} version {}",
                key.name, key.version
            ))
        })
    }

    pub(crate) fn validate(&self) -> Result<()> {
        for task in self.handlers.values() {
            task.validate()?;
        }
        for schedule in self.schedules.values() {
            schedule.validate()?;
            self.handler(schedule.task)?;
        }
        for resource in self.resources.values() {
            for &(_, key) in resource.bindings() {
                self.handler(key)?;
            }
        }
        Ok(())
    }
}

impl App {
    /// Install a versioned handler for this application only.
    #[track_caller]
    pub fn task(mut self, task: Task) -> Self {
        if self
            .registry
            .tasks
            .handlers
            .insert(task.key, task)
            .is_some()
        {
            self.reject(
                Error::Schema("duplicate task name and version".into()),
                crate::Check::error(
                    "nuages.task.duplicate",
                    "Duplicate task name and version.",
                    "Register each version of a task once.",
                ),
            );
        }
        self
    }

    /// Schedule a registered task, sharing the durable cursor across workers.
    #[track_caller]
    pub fn schedule(mut self, schedule: Schedule) -> Self {
        if self
            .registry
            .tasks
            .schedules
            .insert(schedule.name, schedule)
            .is_some()
        {
            self.reject(
                Error::Schema("duplicate schedule name".into()),
                crate::Check::error(
                    "nuages.schedule.duplicate",
                    "Duplicate schedule name.",
                    "Choose a unique schedule name.",
                ),
            );
        }
        self
    }
}

/// Application-local worker and trusted operator interface. This does not
/// expose an HTTP endpoint. Clones compete for work in the same database.
#[derive(Clone)]
pub struct Tasks(Arc<Runtime>);

impl Application {
    /// The application server polls this queue automatically. Test harnesses
    /// and dedicated workers can also drive it directly.
    pub fn tasks(&self) -> Tasks {
        Tasks(self.state.clone())
    }
}
