//! One admission policy per running application. The caller waits before
//! session acquisition or body buffering. A read reserve also leaves room at
//! the entrance, even when every waiting place is occupied by writes.
use super::{App, Project};
use crate::{Error, Metrics, Result, web::Endpoint};
use axum::http::Method;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::{Instant, timeout_at},
};

tokio::task_local! {
    static REQUEST_END: Instant;
}

/// The absolute start deadline for work initiated in the request future.
/// Independently spawned tasks, CLI calls and background workers have no HTTP
/// budget. Polling nested requests must never extend the caller's budget.
pub(crate) fn request_deadline() -> Option<Instant> {
    REQUEST_END.try_with(|value| *value).ok()
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct AdmissionSettings {
    pub(crate) active: Option<u32>,
    pub(crate) queued: u32,
    pub(crate) read_reserve: u32,
    pub(crate) write_reserve: u32,
    pub(crate) wait_timeout: Duration,
}

impl Default for AdmissionSettings {
    fn default() -> Self {
        Self {
            active: None,
            queued: 0,
            read_reserve: 0,
            write_reserve: 0,
            wait_timeout: Duration::from_secs(30),
        }
    }
}

impl App {
    /// Bound concurrent HTTP handlers and additional waiting requests
    /// across all routes. Zero waiting places means fail fast when busy.
    /// Without this setting there is no count gate in the HTTP dispatcher.
    /// Size the upstream limit and each replica for their actual resources.
    #[must_use]
    pub fn request_capacity(mut self, active: u32, queued: u32) -> Self {
        self.admission.active = Some(active);
        self.admission.queued = queued;
        self
    }

    /// Keep this many active places available to GET and HEAD even when
    /// other methods are saturated. This is a subset of [Self::request_capacity],
    /// defaults to zero, and must leave at least one general-purpose place.
    #[must_use]
    pub fn request_read_reserve(mut self, slots: u32) -> Self {
        self.admission.read_reserve = slots;
        self
    }

    /// Leave room for other submissions when a single write operation is busy.
    /// With four active places, one read reserve and one write reserve, the
    /// same operation may occupy two active places plus the shared backlog.
    /// Other operations can still compete with each other for the remaining
    /// capacity. No per-operation limits are installed by default.
    #[must_use]
    pub fn request_write_reserve(mut self, slots: u32) -> Self {
        self.admission.write_reserve = slots;
        self
    }

    /// Limit waiting from HTTP dispatch to admission and starting queued
    /// work like a password check. Defaults to 30 seconds. This does not
    /// abort a running write or bound the transfer of a response body.
    #[must_use]
    pub fn request_wait_timeout(mut self, timeout: Duration) -> Self {
        self.admission.wait_timeout = timeout;
        self
    }
}

impl Project {
    pub(crate) fn request_admission(&self) -> AdmissionSettings {
        self.definition.admission
    }
}

impl AdmissionSettings {
    pub(super) fn validate(self) -> Result<()> {
        if self.wait_timeout.is_zero() || Instant::now().checked_add(self.wait_timeout).is_none() {
            return Err(Error::Invalid("invalid request wait timeout"));
        }
        match self.active {
            Some(active) if active.saturating_sub(self.read_reserve) <= self.write_reserve => Err(
                Error::Invalid("request capacity must exceed the combined reserves"),
            ),
            Some(active)
                if active
                    .checked_add(self.queued)
                    .is_none_or(|sum| sum as usize > Semaphore::MAX_PERMITS) =>
            {
                Err(Error::Invalid("request capacity is too large"))
            }
            None if self.read_reserve != 0 || self.write_reserve != 0 => {
                Err(Error::Invalid("reserves require request capacity"))
            }
            _ => Ok(()),
        }
    }

    pub(super) fn open(self, endpoints: &[Endpoint]) -> Admission {
        let mut operations = BTreeMap::new();
        if let Some(active) = self.active.filter(|_| self.write_reserve != 0) {
            let create = || Lane::new(active - self.read_reserve - self.write_reserve, self.queued);
            // Empty names cannot be registered. Share one lane among OPTIONS
            // and unmatched writes, regardless of the URL or method supplied.
            operations.insert(String::new(), create());
            for ep in endpoints.iter().filter(|ep| is_write(&ep.method)) {
                operations
                    .entry(ep.write_action().to_owned())
                    .or_insert_with(create);
            }
        }
        Admission {
            operations,
            timeout: self.wait_timeout,
            all: self.active.map(|n| Lane::new(n, self.queued)),
            writes: self
                .active
                .filter(|_| self.read_reserve != 0)
                .map(|n| Lane::new(n - self.read_reserve, self.queued)),
        }
    }
}

/// Occupancy at the point of admission. Includes requests across all router
/// clones for a single running application. Wait times exclude handler work.
#[derive(Debug, Default, Clone, Copy, Serialize)]
#[non_exhaustive]
pub struct RequestSnapshot {
    pub active: u64,
    pub waiting: u64,
    pub admitted: u64,
    /// Refused without waiting, because all eligible places were taken.
    pub rejected: u64,
    /// The end of the shared wait budget was reached during admission.
    pub timed_out: u64,
    /// Dropped while waiting for an active slot.
    pub cancelled: u64,
    /// Cumulative admission time for admitted requests in microseconds.
    pub wait_us: u64,
}

#[derive(Default)]
pub(crate) struct RequestCounters {
    active: AtomicU64,
    waiting: AtomicU64,
    admitted: AtomicU64,
    rejected: AtomicU64,
    timed_out: AtomicU64,
    cancelled: AtomicU64,
    wait_us: AtomicU64,
}

impl Metrics {
    /// Per-instance request admission metrics, including full-queue refusals
    /// and wait expirations. All counters except active and waiting accumulate.
    pub fn request_snapshot(&self) -> RequestSnapshot {
        let c = self.requests();
        RequestSnapshot {
            active: c.active.load(Relaxed),
            waiting: c.waiting.load(Relaxed),
            admitted: c.admitted.load(Relaxed),
            rejected: c.rejected.load(Relaxed),
            timed_out: c.timed_out.load(Relaxed),
            cancelled: c.cancelled.load(Relaxed),
            wait_us: c.wait_us.load(Relaxed),
        }
    }
}

struct Lane {
    total: Semaphore,
    active: Semaphore,
}

impl Lane {
    fn new(active: u32, queued: u32) -> Self {
        Self {
            total: Semaphore::new((active + queued) as usize),
            active: Semaphore::new(active as usize),
        }
    }
}

fn is_write(method: &Method) -> bool {
    method != Method::GET && method != Method::HEAD
}

pub(crate) struct Admission {
    operations: BTreeMap<String, Lane>,
    timeout: Duration,
    all: Option<Lane>,
    writes: Option<Lane>,
}

struct Waiting<'a> {
    counts: &'a RequestCounters,
    finished: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.counts.waiting.fetch_sub(1, Relaxed);
        if !self.finished {
            self.counts.cancelled.fetch_add(1, Relaxed);
        }
    }
}

#[must_use]
pub(crate) struct Admitted<'a> {
    counts: &'a RequestCounters,
    _active: [Option<SemaphorePermit<'a>>; 3],
    _total: [Option<SemaphorePermit<'a>>; 3],
}

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        self.counts.active.fetch_sub(1, Relaxed);
    }
}

impl Admission {
    pub(crate) fn scope<F: Future>(&self, work: F) -> impl Future<Output = F::Output> + use<F> {
        let now = Instant::now();
        let end = now.checked_add(self.timeout).unwrap_or(now);
        let end = request_deadline().map_or(end, |outer| end.min(outer));
        REQUEST_END.scope(end, work)
    }

    pub(crate) async fn enter<'a>(
        &'a self,
        method: &Method,
        operation: Option<&str>,
        metrics: &'a Metrics,
    ) -> Result<Admitted<'a>> {
        let counts = metrics.requests();
        let start = Instant::now();
        let deadline = super::request_deadline().ok_or(Error::Internal)?;
        if start >= deadline {
            counts.timed_out.fetch_add(1, Relaxed);
            return Err(Error::Unavailable);
        }
        // The no-count policy needs no per-operation lookup or timer.
        if self.all.is_none() {
            counts.admitted.fetch_add(1, Relaxed);
            counts.active.fetch_add(1, Relaxed);
            return Ok(Admitted {
                counts,
                _active: [None, None, None],
                _total: [None, None, None],
            });
        }
        let write = is_write(method);
        let operation = if write && !self.operations.is_empty() {
            Some(
                self.operations
                    .get(operation.unwrap_or_default())
                    .ok_or(Error::Internal)?,
            )
        } else {
            None
        };
        // Narrowest first. A hot operation cannot take another write's
        // active place while it waits for its own. The outer lane bounds
        // all accepted work, including waiters inside narrower lanes.
        let lanes = [
            operation,
            self.writes.as_ref().filter(|_| write),
            self.all.as_ref(),
        ];
        let mut total = [None, None, None];
        for (permit, lane) in total.iter_mut().zip(lanes) {
            if let Some(lane) = lane {
                *permit = Some(lane.total.try_acquire().map_err(|_| {
                    counts.rejected.fetch_add(1, Relaxed);
                    Error::Unavailable
                })?);
            }
        }
        counts.waiting.fetch_add(1, Relaxed);
        let mut pending = Waiting {
            counts,
            finished: false,
        };
        let acquired = timeout_at(deadline, async {
            let mut active = [None, None, None];
            for (permit, lane) in active.iter_mut().zip(lanes) {
                if let Some(lane) = lane {
                    *permit = Some(lane.active.acquire().await.map_err(|_| Error::Internal)?);
                }
            }
            Ok::<_, Error>(active)
        })
        .await;
        pending.finished = true;
        let now = Instant::now();
        let active = match acquired {
            Ok(permits) if now < deadline => permits?,
            _ => {
                counts.timed_out.fetch_add(1, Relaxed);
                return Err(Error::Unavailable);
            }
        };
        counts.admitted.fetch_add(1, Relaxed);
        counts.active.fetch_add(1, Relaxed);
        counts
            .wait_us
            .fetch_add((now - start).as_micros() as u64, Relaxed);
        Ok(Admitted {
            counts,
            _active: active,
            _total: total,
        })
    }
}
