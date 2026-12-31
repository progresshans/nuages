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
    // A callback already has exclusive (possibly restricted) access to
    // the connection. It must not reborrow or open an independent one.
    Borrowed,
    Active(Arc<Mutex<Slot>>),
}

pub(crate) struct Request {
    runtime: Arc<Runtime>,
    credential: Credential,
    id: String,
    read_only: bool,
}

pub(crate) type Slot = Option<Box<Unit>>;
pub(crate) enum Unit {
    Storage(Transaction),
    Service(Command),
}

impl Unit {
    pub(crate) fn tx(&mut self) -> &mut Transaction {
        match self {
            Self::Storage(tx) => tx,
            Self::Service(cmd) => cmd,
        }
    }

    pub(crate) async fn rollback(self: Box<Self>) -> Result<()> {
        match *self {
            Self::Storage(tx) => tx.rollback().await,
            Self::Service(cmd) => cmd.rollback().await,
        }
    }

    pub(crate) async fn finish<T>(self: Box<Self>, result: Result<T>) -> Result<T> {
        match result {
            Ok(value) => {
                match *self {
                    Self::Storage(tx) => tx.commit().await?,
                    Self::Service(cmd) => cmd.commit().await?,
                }
                Ok(value)
            }
            Err(error) => {
                // Preserve the operation's error when the abort is confirmed.
                self.rollback().await?;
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
        .try_with(|frame| matches!(&frame.frame, Frame::Active(_) | Frame::Borrowed))
        .unwrap_or(false)
}

/// Isolate an application callback that borrows another owner's connection.
pub(crate) fn borrowed<F: Future>(work: F) -> impl Future<Output = F::Output> {
    Frame::Borrowed.bind(work)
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

    async fn begin(self, mode: TxMode, deadline: Option<&crate::Deadline>) -> Result<Box<Unit>> {
        let unit = match self {
            // No application code runs before the first statement. It pins
            // the read view itself, so a separate SELECT 1 is unnecessary.
            Self::Local(runtime) => Unit::Storage(runtime.transaction_for(mode, deadline).await?),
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
                            deadline,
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
                        deadline,
                    )
                    .await?,
            ),
            Self::Restricted => return Err(Error::Forbidden),
            Self::Active(_) | Self::Borrowed => return Err(busy()),
        };
        Ok(Box::new(unit))
    }
}

/// Re-open the original application and credential for every attempt.
pub(crate) async fn begin_retry(deadline: Option<&crate::Deadline>) -> Result<Box<Unit>> {
    let frame = current()?;
    if matches!(&frame, Frame::Request(request) if request.read_only) {
        return Err(Error::Forbidden);
    }
    frame.begin(TxMode::Write, deadline).await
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
    /// Evaluate ordinary model reads in one authenticated, read-only snapshot.
    /// Grants and rows share the same view, even on POST. Accounts suffice,
    /// also when [crate::App::commands] is disabled. Use [Command::with] for
    /// a membership check or named resource on this connection.
    pub async fn read<T>(&self, work: impl IntoFuture<Output = Result<T>>) -> Result<T> {
        independent()?;
        self.snapshot().await?.run(work).await
    }

    /// Read a report that directly borrows the authenticated command.
    /// Use [Self::read] instead when composing model operations. For manual
    /// transaction lifetime or deadlines see [Self::snapshot_with].
    pub async fn read_with<T>(
        &self,
        work: impl AsyncFnOnce(&mut Command) -> Result<T>,
    ) -> Result<T> {
        self.read(Command::with(work)).await
    }
}

// Lend the owner for one explicit operation. The slot stays locked while
// the callback borrows it, so an ambient call fails immediately rather than
// borrowing the connection twice. Dropping the callback aborts the unit.
// Verify identity before returning even when the callback reported an error.
async fn with_owner<O, T>(
    borrow: fn(&mut Unit) -> Result<&mut O>,
    work: impl AsyncFnOnce(&mut O) -> Result<T>,
) -> Result<T> {
    let Frame::Active(unit) = current()? else {
        return Err(Error::Schema(
            "use an active transaction or snapshot".into(),
        ));
    };
    let mut slot = unit.try_lock().map_err(|_| busy())?;
    let tx = transaction(&mut slot)?;
    tx.check_ready()?;
    let token = tx.connection_mut().transaction_token()?;
    let _mutation = (!tx.is_read_only()).then(Mutation::start);
    let mut owner = slot.take().ok_or(Error::Storage)?;
    let result = match borrow(&mut owner) {
        Ok(value) => borrowed(work(value)).await,
        Err(error) => Err(error),
    };
    let conn = owner.tx().connection_mut();
    if let Err(stop) = conn.check_deadline() {
        *slot = Some(owner);
        return Err(stop.into());
    }
    if !token.ptr_eq(&conn.transaction_token()?) {
        return Err(Error::Storage);
    }
    *slot = Some(owner);
    result
}

impl crate::auth::Actor {
    /// The account rechecked inside the active service command or snapshot.
    /// Use this for business rules that must observe the same permissions as
    /// their database operations. Outside a service unit use [Context::actor].
    pub fn current() -> Result<Arc<Self>> {
        let Frame::Active(unit) = current()? else {
            return Err(Error::Schema(
                "use an active service transaction or snapshot".into(),
            ));
        };
        let mut slot = unit.try_lock().map_err(|_| busy())?;
        let tx = transaction(&mut slot)?;
        tx.check_ready()?;
        tx.reader.clone().ok_or(Error::Forbidden)
    }
}

impl Command {
    /// Borrow the current authenticated command for a membership check,
    /// policy-aware query or effect. The command shares the enclosing
    /// [atomic()], [crate::retry_atomic()] or [Context::read] lifetime.
    /// Await model methods outside the callback, after the borrow ends.
    pub async fn with<T>(work: impl AsyncFnOnce(&mut Self) -> Result<T>) -> Result<T> {
        with_owner(
            |unit| match unit {
                Unit::Service(cmd) => Ok(cmd),
                Unit::Storage(_) => Err(Error::Forbidden),
            },
            work,
        )
        .await
    }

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
    /// Borrow the current connection for one explicit operation such as
    /// [Self::after_commit]. Model operations can resume when it returns.
    pub async fn with<T>(work: impl AsyncFnOnce(&mut Self) -> Result<T>) -> Result<T> {
        with_owner(|unit| Ok(unit.tx()), work).await
    }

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
    let mut unit = Box::pin(frame.begin(mode, None)).await?;
    let result = work(unit.tx()).await;
    Box::pin(unit.finish(result)).await
}

/// A lock must still belong to the caller after the read.
pub(super) async fn explicit_write<T>(
    work: impl AsyncFnOnce(&mut Transaction) -> Result<T>,
) -> Result<T> {
    let unit = match current()? {
        Frame::Active(unit) => unit,
        Frame::Restricted | Frame::Borrowed => return Err(Error::Forbidden),
        Frame::Request(request) if request.read_only => return Err(Error::Forbidden),
        _ => {
            return Err(Error::Schema(
                "use atomic, Transaction::run or Command::run for row locks".into(),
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
pub(crate) async fn lend<T>(slot: &mut Slot, work: impl Future<Output = Result<T>>) -> Result<T> {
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
            #[cfg(feature = "images")]
            let keep = match slot.as_deref() {
                Some(Unit::Service(cmd)) => cmd.attachments.len(),
                _ => 0,
            };
            let result = Transaction::savepoint_for(&mut *slot, transaction, async |slot| {
                lend(slot, work).await
            })
            .await;
            // A failed savepoint must release staged files along with its
            // database links, even when the outer command later commits.
            #[cfg(feature = "images")]
            if result.is_err()
                && let Some(Unit::Service(cmd)) = slot.as_deref_mut()
            {
                cmd.attachments.truncate(keep);
            }
            return result;
        }
        run(frame.begin(TxMode::Write, None).await?, work).await
    })
}
