//! One admission policy per running application. The caller waits before
//! session acquisition or body buffering. A read reserve also leaves room at
//! the entrance, even when every waiting place is occupied by writes.
use super::{App, Project};
use crate::{Error, Metrics, Result};
use axum::http::Method;
use serde::Serialize;
use std::{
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
    pub(crate) wait_timeout: Duration,
}

impl Default for AdmissionSettings {
    fn default() -> Self {
        Self {
            active: None,
            queued: 0,
            read_reserve: 0,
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
            Some(active) if active <= self.read_reserve => Err(Error::Invalid(
                "request capacity must exceed the read reserve",
            )),
            Some(active)
                if active
                    .checked_add(self.queued)
                    .is_none_or(|sum| sum as usize > Semaphore::MAX_PERMITS) =>
            {
                Err(Error::Invalid("request capacity is too large"))
            }
            None if self.read_reserve != 0 => {
                Err(Error::Invalid("a read reserve requires request capacity"))
            }
            _ => Ok(()),
        }
    }

    pub(super) fn open(self) -> Admission {
        Admission {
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

pub(crate) struct Admission {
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
    _active: Option<SemaphorePermit<'a>>,
    _write: Option<SemaphorePermit<'a>>,
    _total: Option<SemaphorePermit<'a>>,
    _write_total: Option<SemaphorePermit<'a>>,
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
        metrics: &'a Metrics,
    ) -> Result<Admitted<'a>> {
        let counts = metrics.requests();
        let start = Instant::now();
        let deadline = super::request_deadline().ok_or(Error::Internal)?;
        if start >= deadline {
            counts.timed_out.fetch_add(1, Relaxed);
            return Err(Error::Unavailable);
        }
        let writes = self
            .writes
            .as_ref()
            .filter(|_| method != Method::GET && method != Method::HEAD);
        let full = |_| {
            counts.rejected.fetch_add(1, Relaxed);
            Error::Unavailable
        };
        // No await before taking a place. Never hold an active permit while
        // waiting for a method-specific permit. Reads can use the whole pool.
        let write_total = writes
            .map(|lane| lane.total.try_acquire())
            .transpose()
            .map_err(full)?;
        let total = self
            .all
            .as_ref()
            .map(|lane| lane.total.try_acquire())
            .transpose()
            .map_err(full)?;
        // The no-count policy has no queue and requires no timer allocation.
        if self.all.is_none() {
            counts.admitted.fetch_add(1, Relaxed);
            counts.active.fetch_add(1, Relaxed);
            return Ok(Admitted {
                counts,
                _active: None,
                _write: None,
                _total: total,
                _write_total: write_total,
            });
        }
        counts.waiting.fetch_add(1, Relaxed);
        let mut pending = Waiting {
            counts,
            finished: false,
        };
        let acquired = timeout_at(deadline, async {
            let write = match writes {
                Some(lane) => Some(lane.active.acquire().await.map_err(|_| Error::Internal)?),
                None => None,
            };
            let active = match &self.all {
                Some(lane) => Some(lane.active.acquire().await.map_err(|_| Error::Internal)?),
                None => None,
            };
            Ok::<_, Error>((write, active))
        })
        .await;
        pending.finished = true;
        let now = Instant::now();
        let (write, active) = match acquired {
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
            _write: write,
            _total: total,
            _write_total: write_total,
        })
    }
}
