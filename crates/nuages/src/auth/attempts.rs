//! DB-backed fixed windows, shared between processes. A failure window is
//! checked before password work and settled after the result is known.
use super::{Accounts, Actor, Auth, Conn, Dialect, Error, Pool, Result, db, digest};

#[derive(Clone, Copy)]
pub(super) struct Window {
    max: u32,
    seconds: u32,
}

impl Window {
    pub(super) const DEFAULT: Self = Self {
        max: 10,
        seconds: 5 * 60,
    };

    pub(super) fn valid(self) -> bool {
        self.max > 0 && self.seconds > 0
    }

    fn budget(self, action: &'static str, subject: &str) -> Budget {
        Budget {
            key: digest(action, &subject.to_ascii_lowercase()),
            window: self,
        }
    }
}

// Both unset and delegated policies skip password counters. Only explicit
// delegation means the application has chosen where those limits live.
#[derive(Clone, Copy)]
pub(super) enum LoginLimit {
    Unset,
    Local(Window),
    External,
}

impl LoginLimit {
    pub(super) fn window(self) -> Option<Window> {
        match self {
            Self::Local(window) => Some(window),
            Self::Unset | Self::External => None,
        }
    }
}

impl Accounts {
    /// Limit attempts per account operation and normalized subject, including
    /// reset requests and verification links. Defaults to 10 in 300 seconds.
    /// This also protects local staff factors when login failure counting
    /// is unset or delegated. It never enables a password failure limit.
    #[must_use]
    pub fn account_action_limit(mut self, attempts: u32, seconds: u32) -> Self {
        self.action_limit = Window {
            max: attempts,
            seconds,
        };
        self
    }

    /// Opt in to a shared database window for failed local sign-ins,
    /// including unknown accounts and invalid factors. A success neither
    /// spends nor resets the window. Both parameters must be positive.
    /// The last login policy wins, independently of [Self::account_action_limit].
    #[must_use]
    pub fn login_failure_limit(mut self, failures: u32, seconds: u32) -> Self {
        self.login_limit = LoginLimit::Local(Window {
            max: failures,
            seconds,
        });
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

    pub(crate) fn login_limit_unset(&self) -> bool {
        matches!(self.login_limit, LoginLimit::Unset)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Budget {
    key: [u8; 32],
    window: Window,
}

impl Auth {
    pub(super) async fn attempt(&self, action: &'static str, subject: &str) -> Result<()> {
        self.config
            .action_limit
            .budget(action, subject)
            .record(&self.pool)
            .await
    }

    pub(super) fn login_failure_budget(&self, name: &str) -> Option<Budget> {
        self.config
            .login_limit
            .window()
            .map(|limit| limit.budget("login", name))
    }

    pub(super) fn staff_factor_budget(&self, user: &Actor) -> Option<Budget> {
        (self.config.login_limit.window().is_none()
            && self.config.staff_mfa_enabled()
            && user.is_staff())
        .then(|| {
            self.config
                .action_limit
                .budget("login-factor", &user.id.to_string())
        })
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
            && count >= i64::from(self.window.max)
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
            (1, now + i64::from(self.window.seconds))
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
