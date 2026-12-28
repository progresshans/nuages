//! One budget for hashing, verification and rehashing across clones of this Auth.
use super::{Accounts, Error, Result};
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    sync::{Semaphore, oneshot},
    task::spawn_blocking,
    time::{Instant, timeout_at},
};

// During a migration, each slot must still accommodate an old credential.
// Verification and rehashing use the same slot sequentially.
pub(super) const MIB_PER_JOB: u32 = 19;

#[derive(Clone, Copy, Default)]
pub(in crate::auth) struct Limits {
    workers: Option<u16>,
    queued: Option<u16>,
    budget_mib: Option<u32>,
    pub(super) max_wait: Option<Duration>,
}

impl Accounts {
    /// Set both simultaneous jobs and additional waiting places for this
    /// Auth and all its clones. Later setters replace only their own values.
    #[must_use]
    pub fn password_capacity(self, workers: u16, queued: u16) -> Self {
        self.password_workers(workers)
            .password_queue_capacity(queued)
    }

    /// Limit concurrent password calculations without changing the backlog.
    /// By default, leave one CPU per eight available for other work.
    /// An explicit positive count can override that estimate, but must still
    /// fit any configured [Self::password_memory_budget_mib].
    #[must_use]
    pub fn password_workers(mut self, workers: u16) -> Self {
        self.password_limits.workers = Some(workers);
        self
    }

    /// Set an optional cap on additional waiting jobs for this Auth and
    /// its clones. HTTP requests already share server admission. Leave
    /// this unset for no extra queue cap, or set zero to reject immediately
    /// when all computation slots are occupied.
    #[must_use]
    pub fn password_queue_capacity(mut self, queued: u16) -> Self {
        self.password_limits.queued = Some(queued);
        self
    }

    /// Bound the sum of Argon2 memory settings across active password jobs.
    /// Allow at least 19 MiB for any supported local credential. This excludes
    /// the HTTP server, allocator overhead, queued requests and other services.
    /// An explicit worker count that does not fit fails validation.
    #[must_use]
    pub fn password_memory_budget_mib(mut self, mib: u32) -> Self {
        self.password_limits.budget_mib = Some(mib);
        self
    }

    /// Optionally shorten the time a job may wait to start. An HTTP job
    /// always respects the original request deadline. A caller outside a
    /// request has no start deadline unless one is specified here. Already
    /// running calculations keep their slots until they finish.
    #[must_use]
    pub fn password_max_wait(mut self, delay: Duration) -> Self {
        self.password_limits.max_wait = Some(delay);
        self
    }
}

impl Limits {
    pub(in crate::auth) fn resolve(self) -> Result<(u16, Option<u16>)> {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        self.resolve_for(cpus)
    }
    fn resolve_for(self, cpus: usize) -> Result<(u16, Option<u16>)> {
        if self
            .max_wait
            .is_some_and(|limit| limit.is_zero() || Instant::now().checked_add(limit).is_none())
        {
            return Err(Error::Invalid("invalid password wait time"));
        }
        let allowed = self
            .budget_mib
            .map_or(u32::from(u16::MAX), |mib| mib / MIB_PER_JOB);
        // This is a concurrency estimate, not a reservation of specific CPUs.
        // Saturate before narrowing, even with an unusually large user budget.
        let workers = self.workers.unwrap_or_else(|| {
            let automatic = (cpus - cpus / 8).max(1);
            let automatic = u16::try_from(automatic).unwrap_or(u16::MAX);
            u32::from(automatic).min(allowed) as u16
        });
        if workers == 0 || u32::from(workers) > allowed {
            return Err(Error::Invalid(
                "password workers must fit the configured memory budget (19 MiB per job)",
            ));
        }
        Ok((workers, self.queued))
    }
}

/// Password service activity for one application. Limit values are constant,
/// running/queued are gauges and all other counters accumulate until restart.
/// No account, algorithm or request identifiers are collected.
#[derive(Clone, Copy, Debug, Serialize)]
#[non_exhaustive]
pub struct PasswordSnapshot {
    pub workers: u16,
    /// Extra Auth-specific waiting places, if configured. Some(0) rejects
    /// immediately on saturation. None leaves admission to the caller.
    pub queue_capacity: Option<u16>,
    /// Auth-specific start wait. The server may have less time remaining.
    pub max_wait: Option<Duration>,
    pub running: u64,
    /// Jobs awaiting a permit or a blocking thread. Includes abandoned
    /// submissions until the runtime drains them without doing any work.
    pub queued: u64,
    /// Finished calculations, including invalid credentials.
    pub completed: u64,
    /// Refused before entering the queue because all slots were occupied.
    pub rejected: u64,
    /// Admitted but unable to begin before the deadline.
    pub timed_out: u64,
    /// Cancelled before computation started.
    pub cancelled: u64,
    /// Total wait in microseconds of completed jobs.
    pub wait_us: u64,
    /// Total computation time of completed jobs, including rehash work.
    pub compute_us: u64,
}

#[derive(Default)]
struct Counters {
    running: AtomicU64,
    queued: AtomicU64,
    completed: AtomicU64,
    rejected: AtomicU64,
    timed_out: AtomicU64,
    cancelled: AtomicU64,
    wait_us: AtomicU64,
    compute_us: AtomicU64,
}

#[derive(Clone)]
pub(super) struct Executor {
    workers: u16,
    queue_capacity: Option<u16>,
    max_wait: Option<Duration>,
    capacity: Option<Arc<Semaphore>>,
    available: Arc<Semaphore>,
    counts: Arc<Counters>,
}

impl Executor {
    pub(super) fn new(limits: Limits) -> Result<Self> {
        let (workers, queue_capacity) = limits.resolve()?;
        Ok(Self {
            workers,
            queue_capacity,
            max_wait: limits.max_wait,
            capacity: queue_capacity
                .map(|extra| Arc::new(Semaphore::new(usize::from(workers) + usize::from(extra)))),
            available: Arc::new(Semaphore::new(usize::from(workers))),
            counts: Arc::default(),
        })
    }
    pub(super) fn snapshot(&self) -> PasswordSnapshot {
        let c = &self.counts;
        PasswordSnapshot {
            workers: self.workers,
            queue_capacity: self.queue_capacity,
            max_wait: self.max_wait,
            running: c.running.load(Relaxed),
            queued: c.queued.load(Relaxed),
            completed: c.completed.load(Relaxed),
            rejected: c.rejected.load(Relaxed),
            timed_out: c.timed_out.load(Relaxed),
            cancelled: c.cancelled.load(Relaxed),
            wait_us: c.wait_us.load(Relaxed),
            compute_us: c.compute_us.load(Relaxed),
        }
    }

    pub(super) async fn run<T: Send + 'static, F: FnOnce() -> Result<T> + Send + 'static>(
        &self,
        work: F,
    ) -> Result<T> {
        let since = Instant::now();
        let mut pending = Pending {
            counts: &self.counts,
            deadline: start_deadline(since, crate::app::request_deadline(), self.max_wait)?,
            handled: false,
        };
        pending.check()?;
        // Absent an explicit override, HTTP admission already owns a slot.
        // Direct callers wait asynchronously for the same bounded CPU pool.
        let slot = self
            .capacity
            .as_ref()
            .map(|slots| slots.clone().try_acquire_owned())
            .transpose()
            .map_err(|_| pending.reject())?;
        let queued = Queued::new(&self.counts);
        let worker = pending
            .wait(self.available.clone().acquire_owned())
            .await?
            .map_err(|_| Error::Unavailable)?;

        // Tokio can queue a blocking job even after the client times out
        // or disconnects. Keep CPU and any explicit admission permits with
        // the physical task, handing over the password only once the thread
        // is ready and the waiting caller still has time to start.
        let (ready, thread) = oneshot::channel();
        let task = spawn_blocking(move || {
            let _permits = (worker, slot);
            let (start, go) = oneshot::channel::<(F, Active)>();
            ready.send((start, queued)).map_err(|_| Error::Cancelled)?;
            let (work, _active) = go.blocking_recv().map_err(|_| Error::Cancelled)?;
            work()
        });
        let (start, queued) = pending.wait(thread).await?.map_err(|_| Error::Internal)?;
        pending.handled = true;
        drop(queued);
        let started = Instant::now();
        self.counts.running.fetch_add(1, Relaxed);
        let active = Active {
            counts: self.counts.clone(),
            wait: started - since,
            started,
        };
        start.send((work, active)).map_err(|_| Error::Internal)?;
        task.await.map_err(|_| Error::Internal)?
    }
}

// Queue occupancy follows physical submissions, whereas the deadline
// and cancellation counters follow client futures.
struct Queued(Arc<Counters>);
impl Queued {
    fn new(counts: &Arc<Counters>) -> Self {
        counts.queued.fetch_add(1, Relaxed);
        Self(counts.clone())
    }
}
impl Drop for Queued {
    fn drop(&mut self) {
        self.0.queued.fetch_sub(1, Relaxed);
    }
}

struct Pending<'a> {
    counts: &'a Counters,
    deadline: Option<Instant>,
    handled: bool,
}

fn start_deadline(
    since: Instant,
    request: Option<Instant>,
    local: Option<Duration>,
) -> Result<Option<Instant>> {
    let Some(limit) = local else {
        return Ok(request);
    };
    let end = since
        .checked_add(limit)
        .ok_or(Error::Invalid("invalid password wait time"))?;
    Ok(Some(request.map_or(end, |d| d.min(end))))
}

impl Pending<'_> {
    // A ready future can win timeout_at even when its deadline has just
    // elapsed. Check again before submitting a job or handing over its input.
    async fn wait<T>(&mut self, work: impl Future<Output = T>) -> Result<T> {
        let Some(deadline) = self.deadline else {
            return Ok(work.await);
        };
        let value = timeout_at(deadline, work)
            .await
            .map_err(|_| self.timeout())?;
        self.check()?;
        Ok(value)
    }
    fn check(&mut self) -> Result<()> {
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(self.timeout());
        }
        Ok(())
    }
    fn reject(&mut self) -> Error {
        self.handled = true;
        self.counts.rejected.fetch_add(1, Relaxed);
        Error::Unavailable
    }
    fn timeout(&mut self) -> Error {
        self.handled = true;
        self.counts.timed_out.fetch_add(1, Relaxed);
        Error::Unavailable
    }
}
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if !self.handled {
            self.counts.cancelled.fetch_add(1, Relaxed);
        }
    }
}

struct Active {
    counts: Arc<Counters>,
    wait: Duration,
    started: Instant,
}
impl Drop for Active {
    fn drop(&mut self) {
        self.counts
            .wait_us
            .fetch_add(self.wait.as_micros() as u64, Relaxed);
        self.counts
            .compute_us
            .fetch_add(self.started.elapsed().as_micros() as u64, Relaxed);
        self.counts.completed.fetch_add(1, Relaxed);
        self.counts.running.fetch_sub(1, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    #[test]
    fn automatic_slots_are_bounded_by_cpu_and_mixed_credential_memory() -> Result<()> {
        let base = Accounts::username();
        let (single, backlog) = base.password_limits.resolve_for(1)?;
        assert_eq!(single, 1);
        assert!(backlog.is_none());
        assert!(base.password_limits.max_wait.is_none());
        assert_eq!(base.password_limits.resolve_for(0)?, (1, backlog));
        assert_eq!(base.password_limits.resolve_for(2)?, (2, backlog));
        assert_eq!(base.password_limits.resolve_for(4)?, (4, backlog));
        assert_eq!(base.password_limits.resolve_for(12)?, (11, backlog));
        assert_eq!(base.password_limits.resolve_for(32)?, (28, backlog));
        let huge = base.clone().password_memory_budget_mib(u32::MAX);
        assert_eq!(huge.password_limits.resolve_for(usize::MAX)?.0, u16::MAX);
        let small = base.clone().password_memory_budget_mib(38);
        assert_eq!(small.password_limits.resolve_for(8)?.0, 2);
        assert_eq!(small.password_limits.resolve_for(1)?.0, 1);
        assert!(small.password_capacity(3, 1).validate().is_err());
        assert!(
            base.clone()
                .password_memory_budget_mib(18)
                .validate()
                .is_err()
        );
        assert!(
            base.clone()
                .password_max_wait(Duration::ZERO)
                .validate()
                .is_err()
        );
        assert!(
            base.clone()
                .password_max_wait(Duration::MAX)
                .validate()
                .is_err()
        );
        assert_eq!(
            base.password_capacity(8, 0)
                .password_limits
                .resolve_for(1)?,
            (8, Some(0))
        );
        Ok(())
    }

    #[test]
    fn workers_and_queue_can_be_selected_independently() -> Result<()> {
        let auto = Accounts::username().password_queue_capacity(0);
        assert_eq!(auto.password_limits.resolve_for(11)?, (10, Some(0)));
        let small = auto
            .password_memory_budget_mib(38)
            .password_queue_capacity(9);
        assert_eq!(small.password_limits.resolve_for(11)?, (2, Some(9)));
        assert!(small.clone().password_workers(3).validate().is_err());
        assert!(small.clone().password_workers(0).validate().is_err());
        let fixed = small.password_capacity(2, 8).password_workers(1);
        assert_eq!(fixed.password_limits.resolve_for(11)?, (1, Some(8)));
        let changed = fixed.password_queue_capacity(u16::MAX);
        assert_eq!(changed.password_limits.resolve_for(2)?, (1, Some(u16::MAX)));
        let explicit = changed.password_capacity(2, 0);
        assert_eq!(explicit.password_limits.resolve_for(1)?, (2, Some(0)));
        Ok(())
    }

    #[tokio::test]
    async fn default_waiters_share_cpu_without_a_second_admission_limit() -> Result<()> {
        use std::task::{Context, Waker};

        let executor = Executor::new(Accounts::username().password_workers(1).password_limits)?;
        let snapshot = executor.snapshot();
        assert_eq!((snapshot.queue_capacity, snapshot.max_wait), (None, None));
        let held = executor.available.clone().try_acquire_owned().unwrap();

        // Poll each waiter exactly once. No password calculation, timer or
        // scheduler timing is needed to exceed the former 1,024-place queue.
        let mut waiters = Vec::new();
        {
            let mut cx = Context::from_waker(Waker::noop());
            for _ in 0..1025 {
                let mut work = Box::pin(executor.run(|| Ok(())));
                assert!(work.as_mut().poll(&mut cx).is_pending());
                waiters.push(work);
            }
        }
        let snapshot = executor.snapshot();
        assert_eq!(
            (snapshot.queued, snapshot.rejected, snapshot.running),
            (1025, 0, 0)
        );
        drop(waiters);
        let snapshot = executor.snapshot();
        assert_eq!(
            (snapshot.queued, snapshot.cancelled, snapshot.timed_out),
            (0, 1025, 0)
        );
        drop(held);
        executor.run(|| Ok(())).await?;
        assert_eq!(executor.snapshot().completed, 1);
        Ok(())
    }

    #[tokio::test]
    async fn request_and_local_start_deadlines_can_only_shorten_each_other() -> Result<()> {
        let since = Instant::now();
        let local = Duration::from_secs(30);
        let request = since + Duration::from_secs(10);
        let later = since + Duration::from_secs(60);
        let deadline = |req, limit| start_deadline(since, req, limit).unwrap();
        assert_eq!(deadline(None, None), None);
        assert_eq!(deadline(Some(request), None), Some(request));
        assert_eq!(deadline(None, Some(local)), Some(since + local));
        assert_eq!(deadline(Some(request), Some(local)), Some(request));
        assert_eq!(deadline(Some(later), Some(local)), Some(since + local));

        // An already elapsed request gets no fresh budget even if its permit
        // or thread has become ready by the time this task is polled.
        let expired = Counters::default();
        let mut pending = Pending {
            counts: &expired,
            deadline: start_deadline(since, Some(since), Some(local))?,
            handled: false,
        };
        assert!(matches!(
            pending.wait(std::future::ready(())).await,
            Err(Error::Unavailable)
        ));
        drop(pending);
        assert_eq!(expired.timed_out.load(Relaxed), 1);
        assert_eq!(expired.cancelled.load(Relaxed), 0);
        Ok(())
    }

    async fn until(mut predicate: impl FnMut() -> bool) {
        timeout(Duration::from_secs(5), async {
            while !predicate() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker made progress");
    }

    #[tokio::test]
    async fn queued_and_running_cancellations_have_distinct_permit_lifetimes() -> Result<()> {
        let executor = Executor::new(Accounts::username().password_capacity(1, 1).password_limits)?;
        let observer = executor.clone();
        let (started, signal) = oneshot::channel();
        let (finish, wait) = oneshot::channel::<()>();
        let busy = tokio::spawn(async move {
            executor
                .run(move || {
                    let _ = started.send(());
                    let _ = wait.blocking_recv();
                    Ok(())
                })
                .await
        });
        signal.await.unwrap();
        busy.abort();
        assert!(busy.await.unwrap_err().is_cancelled());
        assert_eq!(observer.snapshot().running, 1);
        let held = observer.clone();
        let pending = tokio::spawn(async move { held.run(|| Ok(())).await });
        until(|| observer.snapshot().queued == 1).await;
        assert!(matches!(
            observer.run(|| Ok(())).await,
            Err(Error::Unavailable)
        ));
        pending.abort();
        assert!(pending.await.unwrap_err().is_cancelled());
        let state = observer.snapshot();
        assert_eq!(
            (state.running, state.queued, state.cancelled, state.rejected),
            (1, 0, 1, 1)
        );
        finish.send(()).unwrap();
        until(|| observer.snapshot().running == 0).await;
        let failed: Result<()> = observer.run(|| Err(Error::Storage)).await;
        assert!(matches!(failed, Err(Error::Storage)));
        let state = observer.snapshot();
        assert_eq!(
            (state.completed, state.rejected, state.timed_out),
            (2, 1, 0)
        );
        Ok(())
    }

    #[tokio::test]
    async fn deadline_and_full_admission_do_not_double_count() -> Result<()> {
        let executor = Executor::new(
            Accounts::username()
                .password_capacity(1, 1)
                .password_max_wait(Duration::from_millis(10))
                .password_limits,
        )?;
        let _busy = executor.available.clone().try_acquire_owned().unwrap();
        assert!(matches!(
            executor.run(|| Ok(())).await,
            Err(Error::Unavailable)
        ));
        let snapshot = executor.snapshot();
        assert_eq!(
            (
                snapshot.queued,
                snapshot.running,
                snapshot.timed_out,
                snapshot.rejected,
                snapshot.cancelled
            ),
            (0, 0, 1, 0, 0)
        );
        assert_eq!(executor.capacity.as_ref().unwrap().available_permits(), 2);
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn overloaded_login_does_not_spend_a_failure() -> Result<()> {
        let app = crate::App::new("Desk")
            .accounts(
                Accounts::username()
                    .login_failure_limit(1, 120)
                    .password_capacity(1, 0),
            )
            .test()
            .await?;
        let auth = app.auth()?;
        let pw = crate::auth::token()?;
        auth.create_user("reader", &pw).await?;
        let guest = auth.session(None).await?;
        let slot = auth
            .passwords
            .executor
            .capacity
            .clone()
            .unwrap()
            .try_acquire_owned()
            .unwrap();
        assert!(matches!(
            auth.login(&guest, "reader", &pw).await,
            Err(Error::Unavailable)
        ));
        assert_eq!(auth.password_capacity_rejections(), 1);
        drop(slot);
        auth.login(&guest, "reader", &pw).await?;
        app.close().await
    }

    #[test]
    fn deadline_includes_the_runtime_blocking_queue() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let executor = Executor::new(
                Accounts::username()
                    .password_capacity(2, 0)
                    .password_max_wait(Duration::from_millis(50))
                    .password_limits,
            )
            .unwrap();
            let (ready, rx) = oneshot::channel();
            let (finish, wait) = oneshot::channel::<()>();
            let blocker = spawn_blocking(move || {
                let _ = ready.send(());
                let _ = wait.blocking_recv();
            });
            rx.await.unwrap();
            let executed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let marker = executed.clone();
            let result = executor
                .run(move || {
                    marker.store(true, Relaxed);
                    Ok(())
                })
                .await;
            assert!(matches!(result, Err(Error::Unavailable)));
            let snapshot = executor.snapshot();
            assert_eq!(
                (
                    snapshot.running,
                    snapshot.queued,
                    snapshot.timed_out,
                    snapshot.cancelled
                ),
                (0, 1, 1, 0)
            );
            let clone = executor.clone();
            let abandoned = tokio::spawn(async move { clone.run(|| Ok(())).await });
            until(|| executor.snapshot().queued == 2).await;
            abandoned.abort();
            assert!(abandoned.await.unwrap_err().is_cancelled());
            assert_eq!(executor.snapshot().cancelled, 1);
            assert_eq!(executor.available.available_permits(), 0);
            assert_eq!(executor.capacity.as_ref().unwrap().available_permits(), 0);
            assert!(matches!(
                executor.run(|| Ok(())).await,
                Err(Error::Unavailable)
            ));
            assert_eq!(executor.snapshot().rejected, 1);
            assert_eq!(executor.snapshot().queued, 2);
            finish.send(()).unwrap();
            blocker.await.unwrap();
            spawn_blocking(|| ()).await.unwrap();
            assert!(!executed.load(Relaxed));
            assert_eq!(executor.snapshot().queued, 0);
            assert_eq!(executor.available.available_permits(), 2);
            assert_eq!(executor.capacity.as_ref().unwrap().available_permits(), 2);
        });
    }
}
