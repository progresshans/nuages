//! Explicit replay of a whole unit of work after a confirmed rollback.
use super::*;
use std::time::Duration;

/// Opt in to replay-safe transaction work. The first attempt is always
/// made. Only a database deadlock or serialization failure during the
/// callback followed by a confirmed rollback can use another attempt.
///
/// Keep the callback free of external effects. Record durable work in the
/// same transaction or use [Transaction::after_commit] for local work.
/// Pool failures, timeouts, user conflicts and COMMIT errors are final.
/// In a Send HTTP handler use an `async move |cmd| { ... }` closure that
/// owns the input and borrows it on each attempt.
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

    async fn run<Owner, T, B, C, R>(
        &self,
        begin: impl Fn() -> B,
        transaction: fn(&mut Owner) -> &mut Transaction,
        mut work: impl AsyncFnMut(&mut Owner) -> Result<T>,
        commit: impl FnOnce(Owner) -> C,
        rollback: impl Fn(Owner) -> R,
    ) -> Result<T>
    where
        B: Future<Output = Result<Owner>>,
        C: Future<Output = Result<()>>,
        R: Future<Output = Result<()>>,
    {
        let mut remaining = self.retries;
        loop {
            let mut owner = begin().await?;
            let conn = transaction(&mut owner).connection_mut();
            let token = conn.transaction_token()?;
            // Work can include a whole checkout, with nested savepoints and
            // driver futures. Keep a single copy out of the enclosing retry
            // and deadline futures, including when multiple attempts race.
            let attempt = Box::pin(work(&mut owner));
            let result = match &self.deadline {
                Some(limit) => limit.wait(attempt).await?,
                None => attempt.await,
            };
            let conn = transaction(&mut owner).connection_mut();
            conn.check_deadline()?;
            if !token.ptr_eq(&conn.transaction_token()?) {
                return Err(Error::Storage);
            }
            let error = match result {
                Ok(value) => {
                    commit(owner).await?;
                    return Ok(value);
                }
                Err(error) => error,
            };
            let restart =
                remaining > 0 && matches!(error, Error::Unavailable) && conn.restart_required();
            if let Err(cleanup) = rollback(owner).await {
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

impl Application {
    /// Execute replay-safe storage work on a fresh transaction per attempt.
    /// The framework commits on success. See [Retry] for the replay boundary.
    pub async fn retry_transaction<T>(
        &self,
        policy: Retry,
        work: impl AsyncFnMut(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        policy
            .run(
                || {
                    self.state
                        .transaction_for(TxMode::Write, policy.deadline.as_ref())
                },
                |tx| tx,
                work,
                Transaction::commit,
                Transaction::rollback,
            )
            .await
    }

    /// Run a trusted local operation, rechecking the operator on every attempt.
    pub async fn retry_command<T>(
        &self,
        user: impl Into<AccountKey>,
        policy: Retry,
        work: impl AsyncFnMut(&mut Command) -> Result<T>,
    ) -> Result<T> {
        let user = user.into();
        policy
            .run(
                || self.start_local(user, TxMode::Write, policy.deadline.as_ref()),
                |cmd| &mut cmd.tx,
                work,
                Command::commit,
                Command::rollback,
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
        work: impl AsyncFnMut(&mut Command) -> Result<T>,
    ) -> Result<T> {
        if self.read_only {
            return Err(Error::Forbidden);
        }
        policy
            .run(
                || self.request_command(TxMode::Write, policy.deadline.as_ref()),
                |cmd| &mut cmd.tx,
                work,
                Command::commit,
                Command::rollback,
            )
            .await
    }
}
