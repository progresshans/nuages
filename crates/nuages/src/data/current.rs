//! The active application is a property of a polled future, not a global
//! pool or a thread. The connection is chosen only at evaluation time.
use super::Transaction;
use crate::{
    Application, Command, Context, Error, Result, app::Runtime, db::TxMode, service::CommandSource,
    web::Credential,
};
use std::sync::{
    Arc, OnceLock, Weak,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::Mutex;

tokio::task_local! {
    static CURRENT: Binding;
    static SELECTION: Option<Weak<crate::db::TransactionState>>;
}

// A binding identifies one poll scope, even if an application or an active
// transaction is borrowed again later. Ordinary queries allocate no token.
struct Binding {
    frame: Frame,
    epoch: OnceLock<Arc<AtomicU64>>,
}

pub(super) struct Origin(Weak<AtomicU64>);

impl Origin {
    pub(super) fn capture(tx: &mut Transaction) -> Result<Self> {
        let token = tx.connection_mut().transaction_token()?;
        if !SELECTION
            .try_with(|lease| {
                lease
                    .as_ref()
                    .is_some_and(|selected| selected.ptr_eq(&token))
            })
            .unwrap_or(false)
        {
            return Err(Error::Invalid(
                "deferred rows need the active query transaction",
            ));
        }
        CURRENT
            .try_with(|scope| Self(Arc::downgrade(scope.epoch.get_or_init(Default::default))))
            .map_err(|_| {
                Error::Invalid("load deferred fields inside the current application scope")
            })
    }

    pub(super) fn version(&self) -> Result<u64> {
        CURRENT
            .try_with(|scope| {
                let epoch = scope.epoch.get()?;
                (self.0.as_ptr() == Arc::as_ptr(epoch)).then(|| epoch.load(Ordering::Acquire))
            })
            .ok()
            .flatten()
            .ok_or(Error::Invalid(
                "deferred row belongs to another query scope",
            ))
    }
}

// A cache hit must never revive a cancelled or expired transaction. Check
// after awaiting the shared initializer so concurrent readers of the same
// field can still coalesce while that initializer holds the only lease.
pub(super) fn ready() -> Result<()> {
    if let Frame::Active(unit) = current()? {
        let mut slot = unit.try_lock().map_err(|_| busy())?;
        transaction(&mut slot)?.check_ready()?;
    }
    Ok(())
}

// An explicit page_as() can be called on an unrelated connection even
// when an ambient application exists. Only the model terminals may bind
// a deferred result, and only for the exact transaction used by that call.
pub(super) async fn selection<M: super::Model, V: super::FromQuery<M>>(
    query: &super::QuerySet<M>,
    tx: &mut Transaction,
    window: super::ProjectionWindow,
    require_one: bool,
) -> Result<super::Page<V>> {
    let token = tx.connection_mut().transaction_token()?;
    SELECTION
        .scope(Some(token), V::__page(query, tx, window, require_one))
        .await
}

// Invalidate on both sides of the operation. A concurrent read may start
// after the writer is admitted but before the commit becomes visible.
pub(super) struct Mutation;
impl Mutation {
    pub(super) fn start() -> Self {
        invalidate();
        Self
    }
}
impl Drop for Mutation {
    fn drop(&mut self) {
        invalidate();
    }
}

fn invalidate() {
    let _ = CURRENT.try_with(|scope| {
        if let Some(epoch) = scope.epoch.get() {
            epoch.fetch_add(1, Ordering::AcqRel);
        }
    });
}

#[derive(Clone)]
pub(crate) enum Frame {
    Local(Arc<Runtime>),
    Request(Arc<Request>),
    Task(Arc<Runtime>, i64, Arc<str>),
    Restricted,
    // A report borrows its command directly. Neither ambient model calls
    // nor another lease may escape the authenticated snapshot.
    BorrowedRead,
    Active(Arc<Mutex<Slot>>),
}

pub(crate) struct Request {
    runtime: Arc<Runtime>,
    credential: Credential,
    id: String,
    read_only: bool,
}

type Slot = Option<Box<Unit>>;
pub(crate) enum Unit {
    Storage(Transaction),
    Service(Command),
}

impl Unit {
    fn tx(&mut self) -> &mut Transaction {
        match self {
            Self::Storage(tx) => tx,
            Self::Service(cmd) => cmd,
        }
    }

    async fn finish<T>(self: Box<Self>, result: Result<T>) -> Result<T> {
        match result {
            Ok(value) => {
                match *self {
                    Self::Storage(tx) => tx.commit().await?,
                    Self::Service(cmd) => cmd.commit().await?,
                }
                Ok(value)
            }
            Err(error) => {
                let rollback = match *self {
                    Self::Storage(tx) => tx.rollback().await,
                    Self::Service(cmd) => cmd.rollback().await,
                };
                // Preserve the operation's error when the abort is confirmed.
                rollback?;
                Err(error)
            }
        }
    }
}

fn current() -> Result<Frame> {
    CURRENT.try_with(|scope| scope.frame.clone()).map_err(|_| {
        Error::Schema("no current application: run this future in Application::scope".into())
    })
}

/// An explicit connection request cannot silently commit independently of
/// the current unit, or wait for a pool slot held by the same future.
pub(crate) fn active() -> bool {
    CURRENT
        .try_with(|frame| matches!(&frame.frame, Frame::Active(_) | Frame::BorrowedRead))
        .unwrap_or(false)
}

pub(crate) fn independent() -> Result<()> {
    if active() {
        return Err(Error::Schema(crate::db::NestedLease.to_string()));
    }
    Ok(())
}

fn busy() -> Error {
    Error::Schema("an atomic block owns one connection; await each operation in sequence".into())
}

impl Frame {
    pub(crate) fn request(ctx: &Context) -> Self {
        if ctx.state.commands
            && ctx.actor().is_some()
            && let Some(credential) = &ctx.credential
        {
            return Self::Request(Arc::new(Request {
                runtime: ctx.state.clone(),
                credential: credential.clone(),
                id: ctx.id.clone(),
                read_only: ctx.read_only,
            }));
        }
        Self::Restricted
    }

    pub(crate) fn bind<F: Future>(self, future: F) -> impl Future<Output = F::Output> {
        SELECTION.scope(
            None,
            CURRENT.scope(
                Binding {
                    frame: self,
                    epoch: OnceLock::new(),
                },
                future,
            ),
        )
    }

    async fn begin(self, mode: TxMode) -> Result<Box<Unit>> {
        let unit = match self {
            // No application code runs before the first statement. It pins
            // the read view itself, so a separate SELECT 1 is unnecessary.
            Self::Local(runtime) => Unit::Storage(runtime.transaction_for(mode, None).await?),
            Self::Request(request) => {
                let mode = if request.read_only {
                    TxMode::Snapshot
                } else {
                    mode
                };
                Unit::Service(
                    request
                        .runtime
                        .command(
                            CommandSource::Request(&request.credential),
                            request.id.clone(),
                            mode,
                            None,
                        )
                        .await?,
                )
            }
            Self::Task(runtime, actor, id) => Unit::Service(
                runtime
                    .command(
                        CommandSource::Task(actor),
                        id.to_string(),
                        TxMode::Write,
                        None,
                    )
                    .await?,
            ),
            Self::Restricted => return Err(Error::Forbidden),
            Self::BorrowedRead => {
                return Err(Error::Schema(
                    "use the supplied command inside Context::read".into(),
                ));
            }
            Self::Active(_) => return Err(busy()),
        };
        Ok(Box::new(unit))
    }
}

/// Trusted, explicitly selected application. Network and job handlers get
/// their restricted execution context from dispatch, never from a global.
impl Application {
    /// Evaluate model operations against this application. This also selects
    /// the database when using more than one independently configured app.
    /// Each terminal operation gets its own transaction unless wrapped in
    /// [atomic]. Spawned tasks must explicitly choose their own application.
    pub fn scope<T>(
        &self,
        work: impl IntoFuture<Output = Result<T>>,
    ) -> impl Future<Output = Result<T>> {
        let frame = Frame::Local(self.state.clone());
        let work = Box::pin(async move { work.await });
        async move {
            independent()?;
            frame.bind(work).await
        }
    }
}

impl Context {
    /// Read one authenticated report, then release its snapshot. Available
    /// with accounts even if [crate::App::commands] is disabled. Grants,
    /// membership checks and every query on the supplied command share the
    /// same view. Use the command directly, including for named resources.
    /// This is read-only even in a POST handler and never retries the closure.
    /// For manual transaction lifetime or deadlines use [Self::snapshot_with].
    pub async fn read<T>(&self, work: impl AsyncFnOnce(&mut Command) -> Result<T>) -> Result<T> {
        independent()?;
        let mut cmd = self.snapshot().await?;
        let token = cmd.connection_mut().transaction_token()?;
        let value = Frame::BorrowedRead.bind(Box::pin(work(&mut cmd))).await;
        if !token.ptr_eq(&cmd.connection_mut().transaction_token()?) {
            return Err(Error::Storage);
        }
        Box::new(Unit::Service(cmd)).finish(value).await
    }
}

impl Command {
    /// Use this already authenticated command, preserving actor, selected
    /// membership and read-only mode. Commit on success, roll back on error.
    pub fn run<T>(
        self,
        work: impl IntoFuture<Output = Result<T>>,
    ) -> impl Future<Output = Result<T>> {
        run_explicit(Unit::Service(self), work)
    }
}

impl Transaction {
    /// Use this transaction for model operations, with its existing scope
    /// and deadline. Commit on success, roll back on error.
    pub fn run<T>(
        self,
        work: impl IntoFuture<Output = Result<T>>,
    ) -> impl Future<Output = Result<T>> {
        run_explicit(Unit::Storage(self), work)
    }
}

// A caller may pass a whole workflow with several joined reads. Pin it
// before building the outer future so run, lend and the task-local scope
// transfer only its handle. As with Application::scope, admission remains
// deferred until the future is polled.
fn run_explicit<T>(
    unit: Unit,
    work: impl IntoFuture<Output = Result<T>>,
) -> impl Future<Output = Result<T>> {
    let unit = Box::new(unit);
    let work = Box::pin(async move { work.await });
    async move {
        independent()?;
        run(unit, work).await
    }
}

// A cancelled statement in a retained atomic block can have an unknown
// result. Do not allow later work or the outer commit to treat it as a no-op.
struct InFlight<'a> {
    tx: &'a mut Transaction,
    done: bool,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.tx.rollback_only = true;
        }
    }
}

pub(super) async fn access<T>(
    mode: TxMode,
    work: impl AsyncFnOnce(&mut Transaction) -> Result<T>,
) -> Result<T> {
    let frame = current()?;
    let _mutation = (mode == TxMode::Write).then(Mutation::start);
    if let Frame::Active(unit) = frame {
        return on_unit(unit, mode, work).await;
    }
    let mut unit = Box::pin(frame.begin(mode)).await?;
    let result = work(unit.tx()).await;
    Box::pin(unit.finish(result)).await
}

/// A lock must still belong to the caller after the read. Batch writes
/// likewise require an explicit unit so they cannot commit in isolation.
pub(super) async fn explicit_write<T>(
    work: impl AsyncFnOnce(&mut Transaction) -> Result<T>,
) -> Result<T> {
    let unit = match current()? {
        Frame::Active(unit) => unit,
        Frame::Restricted | Frame::BorrowedRead => return Err(Error::Forbidden),
        Frame::Request(request) if request.read_only => return Err(Error::Forbidden),
        _ => {
            return Err(Error::Schema(
                "use atomic, Transaction::run or Command::run for locks and conditional writes"
                    .into(),
            ));
        }
    };
    let _mutation = Mutation::start();
    on_unit(unit, TxMode::Write, work).await
}

async fn on_unit<T>(
    unit: Arc<Mutex<Slot>>,
    mode: TxMode,
    work: impl AsyncFnOnce(&mut Transaction) -> Result<T>,
) -> Result<T> {
    let mut guard = unit.try_lock().map_err(|_| busy())?;
    let tx = transaction(&mut guard)?;
    tx.check_ready()?;
    if mode == TxMode::Write {
        tx.require_write()?;
    }
    let mut operation = InFlight { tx, done: false };
    let result = work(operation.tx).await;
    operation.done = true;
    result
}

fn transaction(slot: &mut Slot) -> Result<&mut Transaction> {
    slot.as_deref_mut().map(Unit::tx).ok_or(Error::Storage)
}

// Move, rather than borrow, the unit while polling the inner future. If it
// is cancelled, the outer slot stays empty and can never commit. A child
// holding a guard cannot be mistaken for a completed operation.
async fn lend<T>(slot: &mut Slot, work: impl Future<Output = Result<T>>) -> Result<T> {
    let unit = Arc::new(Mutex::new(slot.take()));
    let result = Frame::Active(unit.clone()).bind(work).await;
    *slot = unit.try_lock().map_err(|_| busy())?.take();
    transaction(slot)?;
    result
}

async fn run<T>(unit: Box<Unit>, work: impl Future<Output = Result<T>>) -> Result<T> {
    let mut slot = Some(unit);
    let result = lend(&mut slot, work).await;
    Box::pin(slot.ok_or(Error::Storage)?.finish(result)).await
}

/// Execute a group of operations in the current application as one unit.
/// Nested blocks use a real database savepoint. Returning an error rolls
/// back the block. Cancellation inside a savepoint aborts the outer unit.
/// This never retries an application future or starts independent tasks.
pub fn atomic<T>(work: impl IntoFuture<Output = Result<T>>) -> impl Future<Output = Result<T>> {
    // Bound the layout of nested blocks. In particular, do not duplicate
    // user futures in the savepoint and root branches of every caller.
    let work = Box::pin(async move { work.await });
    Box::pin(async move {
        let frame = current()?;
        // A savepoint or nested write may change the outer reader's rows.
        let _mutation = Mutation::start();
        if let Frame::Active(unit) = frame {
            let mut slot = unit.try_lock().map_err(|_| busy())?;
            return Transaction::savepoint_for(&mut *slot, transaction, async |slot| {
                lend(slot, work).await
            })
            .await;
        }
        run(frame.begin(TxMode::Write).await?, work).await
    })
}
