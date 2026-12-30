//! Opt-in, value-free counts at the framework statement boundary.
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};

/// Totals for one call to [measure_queries]. These counters describe the work
/// the framework requested, regardless of whether the transaction committed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct QueryStats {
    /// Statement attempts handed to the driver, including errors and retries.
    /// SQL previews or access checks that stop before dispatch add nothing.
    pub statements: u64,
    /// Subset of statements that requested result rows, including streams,
    /// empty results and writes using RETURNING. One fetch can return many
    /// rows. This counts dispatches, not protocol messages or cursor polls.
    pub fetches: u64,
    /// Total parameter slots across attempts, including repeats. Parameter
    /// contents and byte lengths are never captured.
    pub bind_count: u64,
    /// Largest number of parameters in a single dispatched statement.
    pub max_bind_count: u64,
    /// Raw rows delivered by successful fetches or yielded by a stream, before
    /// model decoding, policy filtering and pagination lookahead removal.
    /// A COUNT query returns one row even when its result is zero.
    pub rows_returned: u64,
    /// Driver-reported rows affected by execute calls. Writes using RETURNING
    /// contribute to rows_returned instead. A later rollback does not undo work.
    pub rows_affected: u64,
}

#[derive(Default)]
struct Counters {
    parent: Option<Arc<Counters>>,
    executions: AtomicU64,
    fetches: AtomicU64,
    bind_count: AtomicU64,
    max_bind_count: AtomicU64,
    rows_returned: AtomicU64,
    rows_affected: AtomicU64,
}

tokio::task_local! {
    static CURRENT: Arc<Counters>;
}

fn current() -> Option<Arc<Counters>> {
    CURRENT.try_with(Arc::clone).ok()
}

/// Measure SQL executed by Nuages statements while polling `work`. Returns the
/// original output (including any error) and counts without collecting SQL,
/// parameter values or row contents.
///
/// Counts include nested measurements, other application work directly awaited
/// inside the scope, and each statement used to populate a relationship. A
/// separately spawned task does not inherit the scope. A cancelled measurement
/// returns no totals, but its attempts still count toward an enclosing scope.
///
/// Opening a snapshot inside the scope may add a statement to pin the read
/// view. Open it first to isolate a particular query. Direct driver operations
/// such as BEGIN, COMMIT, SAVEPOINT and connection setup are outside the
/// count. It does not measure network round trips or rows scanned by the server.
///
/// ```no_run
/// # use nuages::{data::measure_queries, prelude::*};
/// # async fn example<M: Model>(tx: &mut Transaction, query: &QuerySet<M>) -> Result<()> {
/// let (page, stats) = measure_queries(tx.page(query, 1, 20)).await;
/// let page = page?;
/// assert_eq!(stats.statements, 1);
/// assert_eq!(stats.rows_returned, page.items.len() as u64 + u64::from(page.has_next));
/// # Ok(())
/// # }
/// ```
pub fn measure_queries<F: IntoFuture>(work: F) -> impl Future<Output = (F::Output, QueryStats)> {
    // Keep the query future out of the caller's state machine. In particular
    // neither assertion nor task-local storage should hold another inline
    // copy of a multi-driver query. IntoFuture still runs inside the scope.
    let work = Box::pin(async move { work.await });
    async move {
        let counters = Arc::new(Counters {
            parent: current(),
            ..Counters::default()
        });
        let output = CURRENT.scope(counters.clone(), work).await;
        let fetches = counters.fetches.load(Relaxed);
        let stats = QueryStats {
            statements: counters.executions.load(Relaxed) + fetches,
            fetches,
            bind_count: counters.bind_count.load(Relaxed),
            max_bind_count: counters.max_bind_count.load(Relaxed),
            rows_returned: counters.rows_returned.load(Relaxed),
            rows_affected: counters.rows_affected.load(Relaxed),
        };
        (output, stats)
    }
}

/// Assert an exact number of statement attempts in a focused test and
/// return the original future's output, including errors. The same dispatch
/// boundary and nesting rules as [measure_queries] apply. No Debug bound is
/// required on the result. A mismatch reports only counts and the call site.
///
/// ```no_run
/// # use nuages::{data::assert_queries, prelude::*};
/// # async fn example<M: Model>(tx: &mut Transaction, items: &QuerySet<M>) -> Result<()> {
/// let count = assert_queries(1, tx.count(items)).await?;
/// # Ok(())
/// # }
/// ```
#[track_caller]
pub fn assert_queries<F: IntoFuture>(expected: u64, work: F) -> impl Future<Output = F::Output> {
    let caller = std::panic::Location::caller();
    let measured = measure_queries(work);
    async move {
        let (output, stats) = measured.await;
        let file = caller.file().rsplit(['/', '\\']).next().unwrap_or("source");
        assert_eq!(
            stats.statements,
            expected,
            "unexpected SQL statement count at {file}:{} ({stats:?})",
            caller.line()
        );
        output
    }
}

// Capture the scope at dispatch. A long stream must not look up task-local
// state for every row. Unmeasured statements allocate no counter or guard.
pub(crate) struct StatementStats(Option<Arc<Counters>>);

impl StatementStats {
    pub(crate) fn execute(binds: usize) -> Self {
        Self::start(binds, |c| &c.executions)
    }

    pub(crate) fn fetch(binds: usize) -> Self {
        Self::start(binds, |c| &c.fetches)
    }

    fn start(binds: usize, field: impl Fn(&Counters) -> &AtomicU64) -> Self {
        let stats = Self(current());
        stats.each(|c| {
            field(c).fetch_add(1, Relaxed);
            c.bind_count.fetch_add(binds as u64, Relaxed);
            c.max_bind_count.fetch_max(binds as u64, Relaxed);
        });
        stats
    }

    pub(crate) fn returned(&self, rows: u64) {
        self.each(|c| {
            c.rows_returned.fetch_add(rows, Relaxed);
        });
    }

    pub(crate) fn affected(&self, rows: u64) {
        self.each(|c| {
            c.rows_affected.fetch_add(rows, Relaxed);
        });
    }

    fn each(&self, record: impl Fn(&Counters)) {
        let mut next = self.0.as_deref();
        while let Some(c) = next {
            record(c);
            next = c.parent.as_deref();
        }
    }
}
