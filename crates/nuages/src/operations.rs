//! Per-application health and aggregate request information.
//! No request paths, identifiers, bodies, or labels come from user input.
pub(crate) mod log;

use crate::{
    Application, Error, Result,
    app::{Registry, Runtime},
    db,
    web::{BodyKind, Endpoint, Format, Response, valid_base},
};
use axum::http::Method;
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// A small, process-local observation handle. Clone it before moving the
/// application into serve. The framework never exposes a metrics URL.
#[derive(Clone, Default)]
pub struct Metrics(Arc<Counters>);

#[derive(Default)]
struct Counters {
    requests: crate::app::RequestCounters,
    database: Activity,
    cleanup: Activity,
    active: AtomicU64,
    completed: AtomicU64,
    server_errors: AtomicU64,
    client_errors: AtomicU64,
    interrupted: AtomicU64,
    elapsed_us: AtomicU64,
    draining: AtomicBool,
}

/// Cumulative timings of one kind of asynchronous operation. A dropped
/// attempt (including a caller's deadline) is counted separately from an
/// operation that completed with an explicit error.
#[derive(Debug, Default, Clone, Copy, Serialize)]
#[non_exhaustive]
pub struct ActivitySnapshot {
    pub attempts: u64,
    pub pending: u64,
    pub failures: u64,
    pub cancelled: u64,
    /// Elapsed wall time up to completion or cancellation, summed across calls.
    pub wait_us: u64,
}

#[derive(Default)]
pub(crate) struct Activity {
    attempts: AtomicU64,
    pending: AtomicU64,
    failures: AtomicU64,
    cancelled: AtomicU64,
    wait_us: AtomicU64,
}

impl Activity {
    pub(crate) fn snapshot(&self) -> ActivitySnapshot {
        ActivitySnapshot {
            attempts: self.attempts.load(Relaxed),
            pending: self.pending.load(Relaxed),
            failures: self.failures.load(Relaxed),
            cancelled: self.cancelled.load(Relaxed),
            wait_us: self.wait_us.load(Relaxed),
        }
    }

    // Hold just the counters and the clock across an await. Wrapping each
    // SQLx future in another async function inflates deeply nested callers.
    pub(crate) fn start(&self) -> Pending<'_> {
        self.attempts.fetch_add(1, Relaxed);
        self.pending.fetch_add(1, Relaxed);
        Pending {
            activity: self,
            start: Instant::now(),
            finished: false,
        }
    }
}

#[must_use]
pub(crate) struct Pending<'a> {
    activity: &'a Activity,
    start: Instant,
    finished: bool,
}

impl Pending<'_> {
    pub(crate) fn finish<T, E>(
        mut self,
        result: std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        if result.is_err() {
            self.activity.failures.fetch_add(1, Relaxed);
        }
        self.finished = true;
        result
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.activity
            .wait_us
            .fetch_add(self.start.elapsed().as_micros() as u64, Relaxed);
        if !self.finished {
            self.activity.cancelled.fetch_add(1, Relaxed);
        }
        self.activity.pending.fetch_sub(1, Relaxed);
    }
}

/// Cumulative counters for this app instance, suitable for sampling.
/// Individual counters are atomic. A snapshot during traffic is approximate.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Snapshot {
    pub in_flight: u64,
    pub responses: u64,
    pub client_errors: u64,
    pub server_errors: u64,
    pub interrupted: u64,
    /// Handler time until responses are ready, excluding network transfer.
    pub elapsed_us: u64,
    pub draining: bool,
}

impl Metrics {
    pub fn snapshot(&self) -> Snapshot {
        let c = &self.0;
        Snapshot {
            in_flight: c.active.load(Relaxed),
            responses: c.completed.load(Relaxed),
            client_errors: c.client_errors.load(Relaxed),
            server_errors: c.server_errors.load(Relaxed),
            interrupted: c.interrupted.load(Relaxed),
            elapsed_us: c.elapsed_us.load(Relaxed),
            draining: c.draining.load(Relaxed),
        }
    }
    /// Runtime pool checkouts, excluding SQL execution and transaction locks.
    pub fn database_snapshot(&self) -> ActivitySnapshot {
        self.0.database.snapshot()
    }
    /// Cleanup passes for images and documents, including deferred cleanup.
    pub fn cleanup_snapshot(&self) -> ActivitySnapshot {
        self.0.cleanup.snapshot()
    }
    pub(crate) fn requests(&self) -> &crate::app::RequestCounters {
        &self.0.requests
    }
    pub(crate) fn database(&self) -> &Activity {
        &self.0.database
    }
    #[cfg(any(feature = "images", feature = "files"))]
    pub(crate) fn cleanup(&self) -> &Activity {
        &self.0.cleanup
    }
    pub(crate) fn drain(&self) {
        self.0
            .draining
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub(crate) fn draining(&self) -> bool {
        self.0.draining.load(std::sync::atomic::Ordering::Acquire)
    }
    pub(crate) fn start(&self) -> Observation<'_> {
        self.0.active.fetch_add(1, Relaxed);
        Observation {
            counters: &self.0,
            start: Instant::now(),
            finished: false,
        }
    }
}

pub(crate) struct Observation<'a> {
    counters: &'a Counters,
    start: Instant,
    finished: bool,
}
impl Observation<'_> {
    pub(crate) fn finish(mut self, status: u16) -> u64 {
        let micros = self.start.elapsed().as_micros() as u64;
        self.counters.elapsed_us.fetch_add(micros, Relaxed);
        self.counters.completed.fetch_add(1, Relaxed);
        let errors = match status {
            400..=499 => Some(&self.counters.client_errors),
            500..=599 => Some(&self.counters.server_errors),
            _ => None,
        };
        if let Some(count) = errors {
            count.fetch_add(1, Relaxed);
        }
        self.finished = true;
        micros
    }
}
impl Drop for Observation<'_> {
    fn drop(&mut self) {
        self.counters.active.fetch_sub(1, Relaxed);
        if !self.finished {
            self.counters.interrupted.fetch_add(1, Relaxed);
        }
    }
}

impl Runtime {
    async fn ready(&self, timeout: Duration) -> Result<()> {
        if self.metrics.draining() {
            return Err(Error::Unavailable);
        }
        tokio::time::timeout(timeout, db::query("SELECT 1").fetch_one(&self.pool))
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(|_| Error::Unavailable)?;
        if self.metrics.draining() {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
}

impl Application {
    /// Obtain an observation handle without adding a monitoring server.
    pub fn metrics(&self) -> Metrics {
        self.state.metrics.clone()
    }
    /// Check that the app is accepting work and can use a database connection.
    pub async fn ready(&self, timeout: Duration) -> Result<()> {
        if timeout.is_zero() {
            return Err(Error::Invalid("readiness timeout"));
        }
        self.state.ready(timeout).await
    }
}

pub(crate) fn register(registry: &mut Registry, base: &str, timeout: Duration) -> Result<()> {
    if !valid_base(base) || timeout.is_zero() {
        return Err(Error::Schema(
            "health checks require a path prefix ending in / and a positive timeout".into(),
        ));
    }
    registry.endpoints.push(Endpoint::new(
        "nuages_live",
        Method::GET,
        format!("{base}live/"),
        Format::Static,
        BodyKind::Empty,
        None,
        |_| async { Ok(Response::empty()) },
    ));
    registry.endpoints.push(Endpoint::new(
        "nuages_ready",
        Method::GET,
        format!("{base}ready/"),
        Format::Static,
        BodyKind::Empty,
        None,
        move |ctx| async move {
            ctx.state.ready(timeout).await?;
            Ok(Response::empty())
        },
    ));
    Ok(())
}

#[cfg(all(test, feature = "sqlite"))]
mod tests;
