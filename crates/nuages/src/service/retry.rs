//! Explicit replay of a whole unit of work after a confirmed rollback.
use super::*;
use crate::data::current::{self, Unit};
use std::time::Duration;

/// Opt in to replay-safe transaction work. The first attempt is always
/// made. Only a database deadlock or serialization failure during the
/// callback followed by a confirmed rollback can use another attempt.
///
/// Keep the callback free of external effects. Record durable work in the
/// same transaction or use [Transaction::after_commit] for local work.
/// Pool failures, timeouts, user conflicts and COMMIT errors are final.
/// Pass [retry_atomic] an `async move || { ... }` closure that owns its input
/// and borrows it on each attempt. For explicit commands borrow the supplied
/// command directly, without starting ambient ORM work in the same callback.
#[derive(Debug, Clone)]
pub struct Retry {
    retries: u32,
    delay: Duration,
    deadline: Option<Deadline>,
}

impl Retry {
    /// Compatibility spelling of [Self::max_retries].
    pub fn new(retries: u32) -> Self {
        Self::max_retries(retries)
    }

    /// Additional attempts after the initial transaction. Zero still runs
    /// the operation once. Never retry an unknown commit outcome.
    pub fn max_retries(retries: u32) -> Self {
        Self {
            retries,
            delay: Duration::ZERO,
            deadline: None,
        }
    }

    /// Wait between attempts, after releasing the old connection.
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Share one cancellation and time budget across all attempts and waits.
    pub fn deadline(mut self, deadline: &Deadline) -> Self {
        self.deadline = Some(deadline.clone());
        self
    }

    async fn run<T, B: Future<Output = Result<Box<Unit>>>>(
        &self,
        begin: impl Fn() -> B,
        mut work: impl AsyncFnMut() -> Result<T>,
    ) -> Result<T> {
        current::independent()?;
        let mut remaining = self.retries;
        loop {
            let mut slot = Some(begin().await?);
            // Each attempt owns its authenticated connection until the entire
            // callback has finished. Keep one copy of the work future across
            // the deadline and retry machinery, even for a complex checkout.
            let attempt = Box::pin(current::lend(&mut slot, work()));
            let result = match &self.deadline {
                Some(limit) => limit.wait(attempt).await?,
                None => attempt.await,
            };
            let mut unit = slot.ok_or(Error::Storage)?;
            let conn = unit.tx().connection_mut();
            conn.check_deadline()?;
            let error = match result {
                Ok(value) => return unit.finish(Ok(value)).await,
                Err(error) => error,
            };
            let restart =
                remaining > 0 && matches!(error, Error::Unavailable) && conn.restart_required();
            if let Err(cleanup) = unit.rollback().await {
                tracing::error!(reason = cleanup.code(), "transaction rollback failed");
                return Err(error);
            }
            if !restart {
                return Err(error);
            }
            remaining -= 1;
            if !self.delay.is_zero() {
                let wait = tokio::time::sleep(self.delay);
                match &self.deadline {
                    Some(limit) => limit.wait(wait).await?,
                    None => wait.await,
                }
            }
        }
    }
}

/// Run a replay-safe write in the current application, creating a new
/// transaction and rechecking the credential on each attempt. Repeat
/// membership and business checks in the closure. Never replay an already
/// running transaction, an arbitrary future or a user-visible side effect.
/// See [Retry] for retryable failures and deadlines.
pub async fn retry_atomic<T>(policy: Retry, work: impl AsyncFnMut() -> Result<T>) -> Result<T> {
    policy
        .run(|| current::begin_retry(policy.deadline.as_ref()), work)
        .await
}

impl Application {
    /// Execute replay-safe storage work on a fresh transaction per attempt.
    /// The framework commits on success. See [Retry] for the replay boundary.
    pub async fn retry_transaction<T>(
        &self,
        policy: Retry,
        mut work: impl AsyncFnMut(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        policy
            .run(
                || async {
                    let tx = self
                        .state
                        .transaction_for(TxMode::Write, policy.deadline.as_ref())
                        .await?;
                    Ok(Box::new(Unit::Storage(tx)))
                },
                async move || Transaction::with(&mut work).await,
            )
            .await
    }

    /// Run a trusted local operation, rechecking the operator on every attempt.
    pub async fn retry_command<T>(
        &self,
        user: impl Into<AccountKey>,
        policy: Retry,
        mut work: impl AsyncFnMut(&mut Command) -> Result<T>,
    ) -> Result<T> {
        let user = user.into();
        policy
            .run(
                || async {
                    let cmd = self
                        .start_local(user, TxMode::Write, policy.deadline.as_ref())
                        .await?;
                    Ok(Box::new(Unit::Service(cmd)))
                },
                async move || Command::with(&mut work).await,
            )
            .await
    }
}

impl Context {
    /// Replay a write command, checking the request credential on each attempt.
    /// Repeat membership and business checks inside `work`. See [Retry].
    pub async fn retry_command<T>(
        &self,
        policy: Retry,
        mut work: impl AsyncFnMut(&mut Command) -> Result<T>,
    ) -> Result<T> {
        if self.read_only {
            return Err(Error::Forbidden);
        }
        policy
            .run(
                || async {
                    let cmd = self
                        .request_command(TxMode::Write, policy.deadline.as_ref())
                        .await?;
                    Ok(Box::new(Unit::Service(cmd)))
                },
                async move || Command::with(&mut work).await,
            )
            .await
    }
}
