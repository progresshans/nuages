//! DB-backed fixed windows, shared between processes. A failure window is
//! checked before password work and settled after the result is known.
use super::{Accounts, Actor, Auth, Conn, Dialect, Error, Pool, Result, db, digest};

#[derive(Clone, Copy)]
pub(super) enum LoginLimit {
    Default,
    AllAttempts,
    Failures(u32, u32),
    External,
}

impl LoginLimit {
    pub(super) fn valid(self) -> bool {
        !matches!(self, Self::Failures(0, _) | Self::Failures(_, 0))
    }
}

impl Accounts {
    /// Count all attempts per operation and normalized subject, including
    /// unknown accounts. Explicitly setting this retains the legacy login
    /// behavior (including successful and rejected attempts), unless a
    /// login-specific policy is also set, in either order.
    #[must_use]
    pub fn attempt_limit(mut self, attempts: u32, seconds: u32) -> Self {
        self.attempts = attempts;
        self.window = seconds;
        if matches!(self.login_limit, LoginLimit::Default) {
            self.login_limit = LoginLimit::AllAttempts;
        }
        self
    }

    /// Count failed local sign-ins, including unknown accounts and invalid
    /// factors, across processes. A success neither spends nor resets a
    /// window. Other operations retain their separate attempt budgets.
    #[must_use]
    pub fn login_failure_limit(mut self, failures: u32, seconds: u32) -> Self {
        self.login_limit = LoginLimit::Failures(failures, seconds);
        self
    }

    /// Let the app or its upstream service enforce equivalent password
    /// throttling on every entry point. This does not turn off local staff
    /// factor protection, recovery limits or password compute limits.
    #[must_use]
    pub fn external_login_limit(mut self) -> Self {
        self.login_limit = LoginLimit::External;
        self
    }

    pub(crate) fn delegates_login_limit(&self) -> bool {
        matches!(self.login_limit, LoginLimit::External)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Budget {
    key: [u8; 32],
    max: u32,
    seconds: u32,
}

impl Auth {
    fn budget(&self, action: &'static str, subject: &str) -> Budget {
        Budget {
            key: digest(action, &subject.to_ascii_lowercase()),
            max: self.config.attempts,
            seconds: self.config.window,
        }
    }

    pub(super) async fn attempt(&self, action: &'static str, subject: &str) -> Result<()> {
        self.budget(action, subject).record(&self.pool).await
    }

    pub(super) async fn begin_login(&self, name: &str) -> Result<Option<Budget>> {
        let budget = self.budget("login", name);
        match self.config.login_limit {
            LoginLimit::Default => Ok(Some(budget)),
            LoginLimit::Failures(max, seconds) => Ok(Some(Budget {
                max,
                seconds,
                ..budget
            })),
            LoginLimit::AllAttempts => {
                budget.record(&self.pool).await?;
                Ok(None)
            }
            LoginLimit::External => Ok(None),
        }
    }

    pub(super) fn staff_factor_budget(&self, user: &Actor) -> Option<Budget> {
        (self.config.delegates_login_limit() && self.config.staff_mfa_enabled() && user.is_staff())
            .then(|| self.budget("login-factor", &user.id.to_string()))
    }
}

impl Budget {
    // Do not create an attempt row just to sign in. After verification,
    // recheck the current count under lock before issuing a new session.
    pub(super) async fn check(self, conn: &mut Conn, lock: bool) -> Result<()> {
        self.read(conn, lock).await.map(|_| ())
    }

    async fn read(self, conn: &mut Conn, lock: bool) -> Result<Option<(i64, i64, i64)>> {
        let dialect = conn.dialect();
        let state = db::query_as::<(i64, i64, i64)>(format!(
            "SELECT attempts, retry_at, {} FROM nuages_attempt WHERE subject = ?{}",
            dialect.now(),
            if lock { dialect.for_update() } else { "" },
        ))
        .bind(self.key.as_slice())
        .fetch_optional(conn)
        .await?;
        if let Some((count, end, now)) = state
            && now < end
            && count >= i64::from(self.max)
        {
            return Err(Error::RateLimited((end - now) as u64));
        }
        Ok(state)
    }

    pub(super) async fn record(self, pool: &Pool) -> Result<()> {
        let dialect = pool.dialect();
        let mut tx = pool.begin_write().await?;
        db::query(format!(
            "DELETE FROM nuages_attempt WHERE retry_at <= {}",
            dialect.now()
        ))
        .execute(&mut *tx)
        .await?;
        self.record_on(&mut tx).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }

    /// Reserve and lock the subject before checking the budget. MySQL can
    /// report a matched row even when the upsert changed nothing. Only the
    /// locked count and clock decide whether this failure is admitted.
    pub(super) async fn record_on(self, conn: &mut Conn) -> Result<()> {
        let dialect = conn.dialect();
        let reserve = match dialect {
            Dialect::MySql => {
                "INSERT INTO nuages_attempt (subject, attempts, retry_at)
                VALUES (?, 0, 0) ON DUPLICATE KEY UPDATE subject = subject"
            }
            Dialect::Postgres => {
                // Hold the existing row through the following clock read,
                // even if a concurrent cleanup crosses the expiry boundary.
                "INSERT INTO nuages_attempt (subject, attempts, retry_at)
                VALUES (?, 0, 0) ON CONFLICT(subject) DO UPDATE SET subject = EXCLUDED.subject"
            }
            Dialect::Sqlite => {
                "INSERT INTO nuages_attempt (subject, attempts, retry_at)
                VALUES (?, 0, 0) ON CONFLICT(subject) DO NOTHING"
            }
        };
        db::query(reserve)
            .bind(self.key.as_slice())
            .execute(&mut *conn)
            .await?;
        let (count, end, now) = self.read(conn, true).await?.ok_or(Error::Storage)?;
        let (next, deadline) = if now >= end {
            (1, now + i64::from(self.seconds))
        } else {
            (count + 1, end)
        };
        db::query("UPDATE nuages_attempt SET attempts = ?, retry_at = ? WHERE subject = ?")
            .bind(next)
            .bind(deadline)
            .bind(self.key.as_slice())
            .execute(conn)
            .await?;
        Ok(())
    }
}
