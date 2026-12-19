//! Username accounts, server-side browser sessions and opt-in local recovery.
//!
//! The router owns origin checks and must call [`Session::verify_csrf`] before
//! dispatching a cookie-authenticated mutation. Administrative methods are for
//! trusted local commands, never for binding arbitrary public request fields.

mod accounts;
mod model;
mod password;
mod recovery;
mod session;

use std::{any::TypeId, collections::BTreeSet, path::PathBuf, sync::Arc};

use rand::{RngCore, rngs::OsRng};
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

use crate::error::{Error, FieldError, Result};
use model::{UserModel, UserTable};
use password::Passwords;
pub use recovery::ResetMail;
use recovery::{Mailbox, MailboxConfig};
pub use session::{Session, cookie_name, cookie_value};

pub(crate) const SCHEMA: &str = include_str!("schema.sql");
pub(crate) const CONFIRM_PATH: &str = "/auth/password/confirm/";

/// Defaults for a standalone app. Enable recovery explicitly in development.
/// Durations are in whole seconds and enforced by the shared SQLite database.
#[derive(Clone)]
pub struct Accounts {
    model: UserModel,
    signup: bool,
    confirm: bool,
    identifier: fn(&str) -> String,
    min_password: usize,
    hash_workers: u16,
    hash_queue: u16,
    idle: u32,
    absolute: u32,
    reset_ttl: u32,
    attempts: u32,
    window: u32,
    mailbox: Option<MailboxConfig>,
    reset_url: Option<String>,
}

impl Default for Accounts {
    fn default() -> Self {
        Self::username().signup().password_confirmation()
    }
}

impl Accounts {
    /// Start with local account provisioning only. SQLite NOCASE folds ASCII
    /// letters. All other characters compare literally after normalization.
    pub fn username() -> Self {
        Self {
            model: UserModel::of::<crate::User>(),
            signup: false,
            confirm: false,
            identifier: |name| name.trim().to_owned(),
            min_password: 15,
            hash_workers: 2,
            hash_queue: 8,
            idle: 30 * 60,
            absolute: 12 * 60 * 60,
            reset_ttl: 15 * 60,
            attempts: 10,
            window: 5 * 60,
            mailbox: None,
            reset_url: None,
        }
    }

    #[must_use]
    pub fn signup(mut self) -> Self {
        self.signup = true;
        self
    }

    #[must_use]
    pub fn password_confirmation(mut self) -> Self {
        self.confirm = true;
        self
    }

    /// Configure the canonical username used for display, lookup, uniqueness
    /// and throttling before provisioning users. Use an idempotent function.
    #[must_use]
    pub fn identifier(mut self, normalize: fn(&str) -> String) -> Self {
        self.identifier = normalize;
        self
    }

    /// Minimum Unicode scalar count for new passwords. Never truncate secrets.
    #[must_use]
    pub fn min_password_chars(mut self, min: usize) -> Self {
        self.min_password = min;
        self
    }

    /// Per Auth instance, including clones. Each current hash uses 19 MiB.
    #[must_use]
    pub fn password_capacity(mut self, workers: u16, queued: u16) -> Self {
        self.hash_workers = workers;
        self.hash_queue = queued;
        self
    }

    #[must_use]
    pub fn session_lifetime(mut self, idle: u32, absolute: u32) -> Self {
        self.idle = idle;
        self.absolute = absolute;
        self
    }

    #[must_use]
    pub fn reset_lifetime(mut self, seconds: u32) -> Self {
        self.reset_ttl = seconds;
        self
    }

    /// Count attempts per canonical username and per operation, including
    /// unknown accounts and successful attempts, across all processes.
    #[must_use]
    pub fn attempt_limit(mut self, attempts: u32, seconds: u32) -> Self {
        self.attempts = attempts;
        self.window = seconds;
        self
    }

    /// Development only. Mail stays in this Auth instance and its clones.
    #[must_use]
    pub fn local_mailbox(mut self) -> Self {
        self.mailbox = Some(MailboxConfig::Memory);
        self
    }

    /// Development only. Use a private directory outside any served tree.
    #[must_use]
    pub fn mailbox_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.mailbox = Some(MailboxConfig::Directory(path.into()));
        self
    }

    /// Use a trusted frontend route, without a query or fragment. A leading
    /// slash resolves against the configured app origin. An absolute URL
    /// requires HTTPS except for local HTTP development. Headless apps must
    /// supply this explicitly to enable the optional recovery endpoints.
    #[must_use]
    pub fn reset_url(mut self, url: impl Into<String>) -> Self {
        self.reset_url = Some(url.into());
        self
    }

    /// Validate settings without starting a runtime, opening the mailbox or
    /// acquiring a database connection.
    pub fn validate(&self) -> Result<()> {
        if self.min_password == 0
            || self.hash_workers == 0
            || self.idle == 0
            || self.idle > self.absolute
            || self.reset_ttl == 0
            || self.attempts == 0
            || self.window == 0
        {
            return Err(Error::Invalid("invalid account limits"));
        }
        if let Some(url) = self.reset_url.as_deref()
            && !recovery::valid_reset_url(url)
        {
            return Err(Error::Schema("invalid password reset URL".into()));
        }
        if let Some(MailboxConfig::Directory(path)) = &self.mailbox
            && path.as_os_str().is_empty()
        {
            return Err(Error::Schema("empty local mailbox directory".into()));
        }
        UserTable::new(self)?;
        Ok(())
    }

    /// The default confirmation link requires the built-in GET page. Only
    /// an explicitly supplied frontend can handle the link in API-only mode.
    pub(crate) fn for_web(mut self, html: bool) -> Self {
        if !html && self.reset_url.is_none() {
            self.mailbox = None;
        }
        self
    }

    pub(crate) fn for_cli(mut self, dir: PathBuf) -> Self {
        if matches!(&self.mailbox, Some(MailboxConfig::Memory)) {
            self.mailbox = Some(MailboxConfig::Directory(dir));
        }
        self
    }

    pub fn signup_enabled(&self) -> bool {
        self.signup
    }

    pub fn confirmation_required(&self) -> bool {
        self.confirm
    }

    pub fn minimum_password_chars(&self) -> usize {
        self.min_password
    }

    /// On a running app, reflects whether web recovery actually has both
    /// a delivery mechanism and a confirmation page.
    pub fn recovery_enabled(&self) -> bool {
        self.mailbox.is_some()
    }
}

/// A request snapshot. Writes must re-read this on their own transaction via
/// [`Auth::actor_on`]. Only the public identity is serializable.
#[derive(Clone, Debug, Serialize)]
pub struct Actor {
    #[serde(skip)]
    model: TypeId,
    #[serde(serialize_with = "string_id")]
    pub id: i64,
    pub username: String,
    #[serde(skip)]
    staff: bool,
    #[serde(skip)]
    permissions: BTreeSet<String>,
}

fn string_id<S: Serializer>(id: &i64, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.collect_str(id)
}

impl Actor {
    /// A different entity with the same table name is still a different key.
    pub fn key_for<M: crate::data::Entity>(&self) -> Option<crate::data::Key<M>> {
        if self.model != TypeId::of::<M>() {
            return None;
        }
        crate::data::Key::new(self.id).ok()
    }

    pub fn is_staff(&self) -> bool {
        self.staff
    }

    pub fn can(&self, permission: &str) -> bool {
        self.permissions.contains(permission)
    }
}

#[derive(Clone)]
pub struct Auth {
    users: UserTable,
    pool: SqlitePool,
    config: Arc<Accounts>,
    passwords: Passwords,
    mailbox: Option<Mailbox>,
}

impl Auth {
    pub(crate) fn new(pool: SqlitePool, config: Accounts) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            users: UserTable::new(&config)?,
            pool,
            passwords: Passwords::new(config.hash_workers, config.hash_queue),
            mailbox: config.mailbox.as_ref().map(Mailbox::open).transpose()?,
            config: Arc::new(config),
        })
    }

    fn actor(
        &self,
        id: i64,
        username: String,
        staff: bool,
        permissions: BTreeSet<String>,
    ) -> Result<Actor> {
        if id <= 0 {
            return Err(Error::Storage);
        }
        Ok(Actor {
            model: self.config.model.id,
            id,
            username,
            staff,
            permissions,
        })
    }

    pub fn config(&self) -> &Accounts {
        &self.config
    }

    /// The conditional upsert consumes a slot before expensive work, even
    /// when the caller drops the request. Never persist the submitted name.
    async fn attempt(&self, action: &'static str, username: &str) -> Result<()> {
        let key = digest(action, &username.to_ascii_lowercase());
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM nuages_attempt WHERE retry_at <= unixepoch()")
            .execute(&mut *tx)
            .await?;
        let accepted = sqlx::query(
            "INSERT INTO nuages_attempt (subject, attempts, retry_at)
             VALUES (?, 1, unixepoch() + ?)
             ON CONFLICT(subject) DO UPDATE SET attempts = attempts + 1 WHERE attempts < ?",
        )
        .bind(key.as_slice())
        .bind(i64::from(self.config.window))
        .bind(i64::from(self.config.attempts))
        .execute(&mut *tx)
        .await?;
        if accepted.rows_affected() == 0 {
            let retry: i64 = sqlx::query_scalar(
                "SELECT MAX(1, retry_at - unixepoch()) FROM nuages_attempt WHERE subject = ?",
            )
            .bind(key.as_slice())
            .fetch_one(&mut *tx)
            .await?;
            return Err(Error::RateLimited(retry as u64));
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0; N];
    OsRng
        .try_fill_bytes(&mut buf)
        .map_err(|_| Error::Internal)?;
    Ok(buf)
}

fn token() -> Result<String> {
    Ok(hex::encode(random_bytes::<32>()?))
}

fn digest(purpose: &str, value: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(purpose.as_bytes())
        .chain_update([0])
        .chain_update(value.as_bytes())
        .finalize()
        .into()
}

/// Localized presentation is separate from field paths and validation codes.
pub fn message(code: &str, korean: bool) -> Option<&'static str> {
    let (ko, en) = match code {
        "invalid_username" => ("사용자 이름을 확인하세요.", "Enter a valid username."),
        "invalid_email" => ("이메일 주소를 확인하세요.", "Enter a valid email address."),
        "password_too_short" => ("비밀번호가 너무 짧습니다.", "The password is too short."),
        "password_mismatch" => (
            "비밀번호가 일치하지 않습니다.",
            "The passwords do not match.",
        ),
        "invalid_credentials" => (
            "사용자 이름이나 비밀번호가 올바르지 않습니다.",
            "The username or password is incorrect.",
        ),
        "invalid_reset_token" => (
            "유효하지 않거나 만료된 링크입니다.",
            "This reset link is invalid or has expired.",
        ),
        _ => return None,
    };
    Some(if korean { ko } else { en })
}

#[cfg(test)]
mod tests;
