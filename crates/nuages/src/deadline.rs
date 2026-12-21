//! A single optional, monotonic deadline and a shared cancellation signal.
use std::time::{Duration, Instant};
use tokio::sync::watch;

use crate::{Error, Result};

/// Storage budget shared by all clones. Pass it to a transaction or service
/// command before acquiring a connection. Cancelling any clone stops all work
/// using this budget. Dropping a handle does not cancel its other owners.
#[derive(Clone, Debug)]
pub struct Deadline {
    at: Option<Instant>,
    cancelled: watch::Sender<bool>,
}

impl Deadline {
    /// Allow explicit cancellation without imposing a time limit.
    pub fn cancellable() -> Self {
        Self {
            at: None,
            cancelled: watch::channel(false).0,
        }
    }

    /// Stop waiting at an absolute monotonic instant.
    pub fn at(instant: Instant) -> Self {
        Self {
            at: Some(instant),
            ..Self::cancellable()
        }
    }

    /// Start the clock immediately, without resetting it between queries.
    pub fn after(duration: Duration) -> Result<Self> {
        Instant::now()
            .checked_add(duration)
            .map(Self::at)
            .ok_or(Error::Invalid("deadline out of range"))
    }

    /// Wake all in-flight operations. A commit already sent to a database
    /// may still complete and is reported as [Error::CommitUnknown].
    pub fn cancel(&self) {
        self.cancelled.send_replace(true);
    }

    /// Cooperatively check this budget during synchronous application work.
    pub fn check(&self) -> Result<()> {
        self.stopped().map_or(Ok(()), |s| Err(s.into()))
    }

    pub(crate) fn stopped(&self) -> Option<Stop> {
        if *self.cancelled.borrow() {
            Some(Stop::Cancelled)
        } else if self.at.is_some_and(|end| Instant::now() >= end) {
            Some(Stop::Timeout)
        } else {
            None
        }
    }

    pub(crate) async fn wait<T>(
        &self,
        work: impl Future<Output = T>,
    ) -> std::result::Result<T, Stop> {
        if let Some(reason) = self.stopped() {
            return Err(reason);
        }
        let mut signal = self.cancelled.subscribe();
        let expiry = async {
            match self.at {
                Some(end) => tokio::time::sleep_until(end.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            _ = signal.wait_for(|v| *v) => Err(Stop::Cancelled),
            _ = expiry => Err(Stop::Timeout),
            output = work => Ok(output),
        }
    }
}

// Preserve the reason through internal statement APIs returning sqlx::Result.
// A driver's own timeout or network error is not an application cancellation.
#[derive(Debug, Clone, Copy, thiserror::Error)]
pub(crate) enum Stop {
    #[error("deadline expired")]
    Timeout,
    #[error("operation cancelled")]
    Cancelled,
    #[error("commit interrupted")]
    CommitUnknown,
}

impl From<Stop> for Error {
    fn from(reason: Stop) -> Self {
        match reason {
            Stop::Timeout => Self::Timeout,
            Stop::Cancelled => Self::Cancelled,
            Stop::CommitUnknown => Self::CommitUnknown,
        }
    }
}

impl From<Stop> for sqlx::Error {
    fn from(reason: Stop) -> Self {
        sqlx::Error::Io(std::io::Error::other(reason))
    }
}

pub(crate) fn interruption(err: &sqlx::Error) -> Option<Error> {
    let sqlx::Error::Io(io) = err else {
        return None;
    };
    io.get_ref()?
        .downcast_ref::<Stop>()
        .copied()
        .map(Into::into)
}
