//! Errors shared by the runtime, storage and HTTP layers.
//! Never use an error from a driver or an operating system as a client message.
use serde::Serialize;
use serde_json::{Value, json};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize)]
pub struct FieldError {
    pub path: Vec<String>,
    pub code: &'static str,
    pub params: Value,
}

impl FieldError {
    pub fn new(field: &str, code: &'static str) -> Self {
        Self {
            path: if field.is_empty() {
                vec![]
            } else {
                vec![field.into()]
            },
            code,
            params: json!({}),
        }
    }

    pub(crate) fn prepend_row(&mut self, group: &str, index: usize) {
        self.path.splice(..0, [group.to_owned(), index.to_string()]);
    }

    pub fn with_params(mut self, params: Value) -> Self {
        self.params = params;
        self
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("invalid schema or configuration: {0}")]
    Schema(String),
    #[error("invalid request: {0}")]
    Invalid(&'static str),
    #[error("login required")]
    LoginRequired,
    #[error("invalid session or request origin")]
    Csrf,
    #[error("access denied")]
    Forbidden,
    #[error("not found")]
    NotFound,
    #[error("multiple results for a single-object query")]
    MultipleObjects,
    #[error("method not allowed")]
    Method,
    #[error("unique constraint violated")]
    Duplicate,
    #[error("reference or constraint conflict")]
    Constraint,
    #[error("a newer revision exists")]
    StaleVersion,
    #[error("application conflict: {0}")]
    Conflict(&'static str),
    #[error("request body too large")]
    BodyLimit,
    #[error("unsupported media type")]
    UnsupportedMedia,
    #[error("validation failed")]
    Validation(Vec<FieldError>),
    #[error("too many attempts; retry in {0}s")]
    RateLimited(u64),
    #[error("request timed out")]
    Timeout,
    #[error("shutdown grace elapsed, reconcile outstanding operations and deliveries")]
    ShutdownTimeout,
    #[error("request cancelled")]
    Cancelled,
    #[error("temporarily unavailable")]
    Unavailable,
    #[error("the requested lock is busy")]
    LockBusy,
    #[error("the selected database cannot provide this lock mode")]
    UnsupportedLock,
    #[error("the commit result is unknown; check the operation before retrying")]
    CommitUnknown,
    #[error("application session value cannot be encoded or decoded")]
    SessionValue,
    #[error("storage error")]
    Storage,
    #[error("internal error")]
    Internal,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid structured data: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    pub fn field(name: &str, code: &'static str) -> Self {
        Self::Validation(vec![FieldError::new(name, code)])
    }

    pub fn code(&self) -> &'static str {
        self.problem().1
    }

    pub fn status(&self) -> u16 {
        self.problem().0
    }

    fn problem(&self) -> (u16, &'static str) {
        match self {
            Self::Invalid(_) => (400, "invalid_request"),
            Self::LoginRequired => (401, "login_required"),
            Self::Forbidden => (403, "forbidden"),
            Self::Csrf => (403, "csrf_failed"),
            Self::NotFound => (404, "not_found"),
            Self::Method => (405, "method_not_allowed"),
            Self::Timeout => (408, "request_timeout"),
            Self::ShutdownTimeout => (503, "shutdown_timeout"),
            Self::Cancelled => (408, "request_cancelled"),
            Self::Duplicate => (409, "duplicate"),
            Self::Constraint => (409, "constraint"),
            Self::Conflict(code) => (409, code),
            Self::StaleVersion => (409, "stale_version"),
            Self::BodyLimit => (413, "body_limit"),
            Self::UnsupportedMedia => (415, "unsupported_media"),
            Self::Validation(_) => (422, "validation_failed"),
            Self::RateLimited(_) => (429, "rate_limited"),
            Self::CommitUnknown => (500, "commit_unknown"),
            Self::Unavailable => (503, "unavailable"),
            Self::LockBusy => (409, "lock_busy"),
            Self::UnsupportedLock => (501, "unsupported_lock_mode"),
            _ => (500, "internal"),
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(err: sqlx::Error) -> Self {
        if let Some(reason) = crate::deadline::interruption(&err) {
            return reason;
        }
        match &err {
            sqlx::Error::Configuration(error) if error.is::<crate::db::NestedLease>() => {
                Self::Schema(crate::db::NestedLease.to_string())
            }
            sqlx::Error::RowNotFound => Self::NotFound,
            sqlx::Error::PoolClosed | sqlx::Error::PoolTimedOut => Self::Unavailable,
            // Numeric overflow in an aggregate, expression or write.
            #[cfg(feature = "sqlite")]
            sqlx::Error::Database(e)
                if e.try_downcast_ref::<sqlx::sqlite::SqliteError>().is_some()
                    && e.message() == "integer overflow" =>
            {
                Self::Constraint
            }
            sqlx::Error::Database(e) if e.code().as_deref() == Some("22003") => Self::Constraint,
            #[cfg(feature = "sqlite")]
            sqlx::Error::Database(e)
                if e.try_downcast_ref::<sqlx::sqlite::SqliteError>().is_some()
                    && e.code().as_deref() == Some("3091") =>
            {
                Self::Constraint
            }
            sqlx::Error::Database(e) if e.is_unique_violation() => Self::Duplicate,
            sqlx::Error::Database(e) if e.is_foreign_key_violation() || e.is_check_violation() => {
                Self::Constraint
            }
            // SQLite implements ON DELETE RESTRICT with an internal
            // trigger (1811), unlike deferred foreign key checks (787).
            // Never disguise an unrelated trigger failure as an FK conflict.
            #[cfg(feature = "sqlite")]
            sqlx::Error::Database(e)
                if e.try_downcast_ref::<sqlx::sqlite::SqliteError>().is_some()
                    && e.code().as_deref() == Some("1811")
                    && e.message() == "FOREIGN KEY constraint failed" =>
            {
                Self::Constraint
            }
            #[cfg(feature = "sqlite")]
            sqlx::Error::Database(e)
                if e.try_downcast_ref::<sqlx::sqlite::SqliteError>().is_some()
                    && e.code()
                        .and_then(|c| c.parse::<u32>().ok())
                        .is_some_and(|c| matches!(c & 255, 5 | 6)) =>
            {
                Self::Unavailable
            }
            #[cfg(feature = "postgres")]
            sqlx::Error::Database(e) if e.code().as_deref() == Some("55P03") => Self::LockBusy,
            #[cfg(feature = "mysql")]
            sqlx::Error::Database(e)
                if e.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>()
                    .is_some_and(|v| v.number() == 3572) =>
            {
                Self::LockBusy
            }
            #[cfg(feature = "postgres")]
            sqlx::Error::Database(e) if matches!(e.code().as_deref(), Some("40P01" | "40001")) => {
                Self::Unavailable
            }
            #[cfg(feature = "mysql")]
            sqlx::Error::Database(e)
                if e.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>()
                    .is_some_and(|v| matches!(v.number(), 1205 | 1213)) =>
            {
                Self::Unavailable
            }
            _ => Self::Storage,
        }
    }
}
