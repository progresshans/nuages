//! Local accounts, server-side browser sessions and opt-in email verification.
//!
//! The router owns origin checks and must call [`Session::verify_csrf`] before
//! dispatching a cookie-authenticated mutation. Administrative methods are for
//! trusted local commands, never for binding arbitrary public request fields.

mod accounts;
pub(crate) use accounts::direct::manager as permission_manager;
mod credentials;
mod email;
#[cfg(feature = "github")]
pub(crate) mod github;
mod identity;
#[cfg(feature = "mfa")]
mod mfa;
mod model;
#[cfg(feature = "mfa")]
pub use mfa::{RecoveryCodes, StaffEnrollment};
#[cfg(any(feature = "mfa", feature = "postgres", feature = "mysql"))]
pub(crate) const STAFF_MFA_SCHEMA: &str = include_str!("mfa.sql");
mod password;
pub use password::PasswordProfile;
mod profile;
mod recovery;
mod session;
#[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
pub(crate) mod social;
mod tokens;

use std::{any::TypeId, collections::BTreeSet, path::PathBuf, sync::Arc};

use crate::db::{self, Conn, Dialect, Pool};
use rand::{RngCore, rngs::OsRng};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{Error, FieldError, Result};
pub use identity::AccountKey;
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) use identity::identity_ddl;
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) use model::module_ddl;
use model::{UserModel, UserTable};
use password::Passwords;
pub(crate) use recovery::LinkText;
pub use recovery::ResetMail;
use recovery::{Mailbox, MailboxConfig};
pub use session::{Session, SessionKey, cookie_name, cookie_value};
pub use tokens::IssuedToken;
pub(crate) use tokens::TokenAccess;

pub(crate) const SCHEMA: &str = include_str!("schema.sql");
pub(crate) const CONFIRM_PATH: &str = "/auth/password/confirm/";
pub(crate) const VERIFY_PATH: &str = "/auth/email/confirm/";
pub(crate) const EMAIL_SCHEMA: &str = include_str!("email.sql");
pub(crate) const SESSION_VALUE_SCHEMA: &str = include_str!("session/values.sql");
pub(crate) const TOKEN_SCHEMA: &str = include_str!("tokens.sql");

/// Defaults for a standalone app. Enable recovery by choosing a mailbox.
/// Durations are in whole seconds and enforced by the shared database.
#[derive(Clone)]
pub struct Accounts {
    model: UserModel,
    #[cfg(feature = "mfa")]
    staff_factor: Option<Arc<mfa::Settings>>,
    identity: Option<identity::Identity>,
    signup: bool,
    profile: Option<profile::Profile>,
    confirm: bool,
    email_login: bool,
    headless: bool,
    identifier: fn(&str) -> String,
    min_password: usize,
    password_policy: password::PasswordPolicy,
    hash_workers: u16,
    hash_queue: u16,
    idle: u32,
    absolute: u32,
    reset_ttl: u32,
    attempts: u32,
    window: u32,
    mailbox: Option<MailboxConfig>,
    mail_capacity: u16,
    origin: String,
    reset_url: Option<String>,
    verification_url: Option<String>,
    tokens: Option<tokens::Tokens>,
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    social: social::Settings,
}

impl Default for Accounts {
    fn default() -> Self {
        Self::username().signup().password_confirmation()
    }
}

impl Accounts {
    /// Start with local account provisioning only. Only ASCII letter case is folded. All other characters compare literally after normalization.
    pub fn username() -> Self {
        Self {
            model: UserModel::of::<crate::User>(),
            #[cfg(feature = "mfa")]
            staff_factor: None,
            identity: None,
            signup: false,
            profile: None,
            confirm: false,
            email_login: false,
            headless: false,
            identifier: |name| name.trim().to_owned(),
            min_password: 15,
            password_policy: password::PasswordPolicy::default(),
            hash_workers: 2,
            hash_queue: 8,
            idle: 30 * 60,
            absolute: 12 * 60 * 60,
            reset_ttl: 15 * 60,
            attempts: 10,
            window: 5 * 60,
            mailbox: None,
            mail_capacity: 16,
            origin: String::new(),
            reset_url: None,
            verification_url: None,
            tokens: None,
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            social: social::Settings::default(),
        }
    }

    /// Sign in and recover by verified email only. The username remains
    /// the public display name and the trusted local management handle.
    /// Public signup requires a mailbox and an HTML or explicit client URL.
    pub fn email() -> Self {
        Self {
            email_login: true,
            ..Self::username()
        }
    }

    pub fn email_login(&self) -> bool {
        self.email_login
    }

    pub(crate) fn login_field(&self) -> &'static str {
        if self.email_login {
            "email"
        } else {
            "username"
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

    /// Configure the canonical display username before provisioning users.
    /// Use an idempotent function. Email lookup uses its own fixed rules.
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

    /// Per Auth instance, including clones. Allow for 19 MiB per active job
    /// while reading mixed credentials even if the new writer uses less.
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

    /// Lifetime of password reset and address ownership links.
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

    /// Use the same mailer for signup, address changes, social verification
    /// and password recovery. External submissions run once after commit.
    /// Set the trusted public origin and any API-only frontend URLs on the app.
    #[must_use]
    pub fn mailer(mut self, mailer: crate::mail::Mailer) -> Self {
        self.mailbox = Some(MailboxConfig::Mailer(mailer));
        self
    }

    /// External account requests admitted per mailer timeout window, per
    /// Auth instance including clones. Empty deliveries count equally. A full
    /// window rejects new issuance before any recipient lookup.
    #[must_use]
    pub fn mail_capacity(mut self, capacity: u16) -> Self {
        self.mail_capacity = capacity;
        self
    }

    /// Development only. Mail stays in this Auth instance and its clones.
    #[must_use]
    pub fn local_mailbox(mut self) -> Self {
        self.mailbox = Some(MailboxConfig::Memory);
        self
    }

    pub(crate) fn local_delivery(&self) -> bool {
        match &self.mailbox {
            None => false,
            Some(MailboxConfig::Mailer(mailer)) => !mailer.requires_https(),
            Some(_) => true,
        }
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

    /// Trusted client page for email ownership links. It must post the
    /// token and password with a CSRF-protected browser session.
    #[must_use]
    pub fn verification_url(mut self, url: impl Into<String>) -> Self {
        self.verification_url = Some(url.into());
        self
    }

    /// Validate settings without starting a runtime, opening the mailbox or
    /// acquiring a database connection.
    pub fn staff_mfa_enabled(&self) -> bool {
        #[cfg(feature = "mfa")]
        {
            self.staff_factor.is_some()
        }
        #[cfg(not(feature = "mfa"))]
        {
            false
        }
    }

    pub fn validate(&self) -> Result<()> {
        #[cfg(feature = "mfa")]
        if let Some(staff) = &self.staff_factor {
            staff.validate()?;
        }
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        self.validate_social()?;
        self.validate_profile()?;
        if let Some(tokens) = &self.tokens {
            tokens.validate()?;
        }
        if self.min_password == 0
            || self.hash_workers == 0
            || self.mail_capacity == 0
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
        if let Some(url) = self.verification_url.as_deref()
            && (!self.email_login || !recovery::valid_reset_url(url))
        {
            return Err(Error::Schema(
                "invalid email verification URL or login mode".into(),
            ));
        }
        if self.email_login && self.signup && !self.verification_enabled() {
            return Err(Error::Schema(
                "email signup requires a mailbox and HTML or an explicit verification_url".into(),
            ));
        }
        if let Some(MailboxConfig::Directory(path)) = &self.mailbox
            && path.as_os_str().is_empty()
        {
            return Err(Error::Schema("empty local mailbox directory".into()));
        }
        if let Some(MailboxConfig::Mailer(mailer)) = &self.mailbox
            && mailer.requires_https()
        {
            for (enabled, url) in [
                (self.recovery_enabled(), self.reset_url.as_deref()),
                (
                    self.verification_enabled(),
                    self.verification_url.as_deref(),
                ),
            ] {
                let base = url.filter(|u| !u.starts_with('/')).unwrap_or(&self.origin);
                if enabled && !base.is_empty() && !base.starts_with("https://") {
                    return Err(Error::Schema(
                        "external account mail requires HTTPS links".into(),
                    ));
                }
            }
        }
        UserTable::new(self)?;
        self.identity_schema()?;
        Ok(())
    }

    /// The default confirmation link requires the built-in GET page. Only
    /// an explicitly supplied frontend can handle the link in API-only mode.
    pub(crate) fn for_web(mut self, html: bool, origin: &str) -> Self {
        self.headless = !html;
        self.origin = origin.to_owned();
        if !self.recovery_enabled() && !self.verification_enabled() {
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

    pub(crate) fn social_access_enabled(&self) -> bool {
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        {
            self.social_providers().next().is_some()
        }
        #[cfg(not(any(feature = "github", feature = "google", feature = "microsoft")))]
        {
            false
        }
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
        self.mailbox.is_some() && (!self.headless || self.reset_url.is_some())
    }

    pub fn verification_enabled(&self) -> bool {
        self.email_login
            && self.mailbox.is_some()
            && (!self.headless || self.verification_url.is_some())
    }
}

#[derive(Clone, Debug)]
struct OrganizationRole {
    root: TypeId,
    table: &'static str,
    key: crate::ObjectId,
    role: std::sync::Arc<str>,
}

/// A request snapshot. [`crate::Context::command`] rechecks the actor inside
/// the service transaction. Only the public identity is serializable.
#[derive(Clone, Debug, Serialize)]
pub struct Actor {
    #[serde(skip)]
    model: TypeId,
    #[serde(skip)]
    organization: Option<OrganizationRole>,
    /// Stable local principal for trusted Auth administration. Use
    /// [Self::public_id] or a typed key in application data and responses.
    #[serde(skip)]
    pub id: i64,
    #[serde(rename = "id")]
    public_id: crate::ObjectId,
    pub username: String,
    #[serde(skip)]
    staff: bool,
    #[serde(skip)]
    permissions: BTreeSet<String>,
}

impl Actor {
    /// The authenticated organization on a scoped resource, only for its
    /// declared root type. Ordinary sessions and global roles have no scope.
    pub fn organization<Root: crate::data::Model>(&self) -> Option<Root::Id> {
        use crate::RecordKey;
        let selected = self
            .organization
            .as_ref()
            .filter(|o| o.root == TypeId::of::<Root>())?;
        Root::Id::from_object_id(selected.key).ok()
    }
    /// The role assigned by the current verified membership. This does not
    /// grant any account-wide permission.
    pub fn organization_role<Root: crate::data::Model>(&self) -> Option<&str> {
        self.organization
            .as_ref()
            .filter(|o| o.root == TypeId::of::<Root>())
            .map(|o| o.role.as_ref())
    }
    pub(crate) fn select_organization<Root: crate::data::Model>(
        &mut self,
        key: Root::Id,
        role: &str,
    ) {
        use crate::RecordKey;
        self.organization = Some(OrganizationRole {
            root: TypeId::of::<Root>(),
            table: Root::TABLE,
            key: key.object_id(),
            role: role.into(),
        });
    }
    pub(crate) fn selected_organization(&self) -> Option<(&'static str, crate::ObjectId)> {
        self.organization.as_ref().map(|o| (o.table, o.key))
    }

    /// A different entity with the same table name is still a different key.
    pub fn key_for<M: crate::data::Entity>(&self) -> Option<crate::data::Key<M>> {
        if self.model != TypeId::of::<M>() || !matches!(self.public_id, crate::ObjectId::Integer(_))
        {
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
    #[cfg(feature = "mfa")]
    enrollment_owner: Arc<()>,
    users: UserTable,
    pool: Pool,
    config: Arc<Accounts>,
    // Mounted resource types include the owning policy marker. Keep only
    // type IDs here, not another reference to the whole application.
    resources: Arc<[TypeId]>,
    passwords: Passwords,
    mailbox: Option<Mailbox>,
}

impl Auth {
    pub(crate) fn new(pool: Pool, config: Accounts) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            users: UserTable::new(&config)?,
            #[cfg(feature = "mfa")]
            enrollment_owner: Arc::new(()),
            pool,
            passwords: Passwords::new(&config),
            mailbox: config
                .mailbox
                .as_ref()
                .map(|m| Mailbox::open(m, config.mail_capacity))
                .transpose()?,
            config: Arc::new(config),
            resources: Arc::default(),
        })
    }

    pub(crate) fn with_resources(mut self, access: &crate::app::ModelAccess) -> Self {
        self.resources = access
            .resources
            .values()
            .map(|r| r.as_ref().type_id())
            .collect();
        self
    }

    pub(crate) fn check_staff_policy<M: crate::Policy<Site>, Site: 'static>(&self) -> Result<()> {
        if !M::STAFF_PERMISSIONS
            || !self
                .resources
                .contains(&TypeId::of::<crate::Resource<M, Site>>())
        {
            return Err(Error::Invalid(
                "expected a mounted resource with this staff policy",
            ));
        }
        Ok(())
    }

    async fn actor(
        &self,
        conn: &mut Conn,
        id: i64,
        username: String,
        staff: bool,
        permissions: BTreeSet<String>,
    ) -> Result<Actor> {
        if id <= 0 {
            return Err(Error::Storage);
        }
        Ok(Actor {
            model: self.config.account_type(),
            organization: None,
            id,
            public_id: self.account_id(conn, id, &username).await?,
            username,
            staff,
            permissions,
        })
    }

    pub fn config(&self) -> &Accounts {
        &self.config
    }

    pub(crate) fn principal_sql_name(&self) -> &str {
        self.users.name()
    }

    /// Reserve and lock a per-subject row before checking the budget. MySQL
    /// can report a matched row even when an upsert made no change. Only the
    /// locked count and clock decide whether this attempt is allowed.
    async fn attempt(&self, action: &'static str, username: &str) -> Result<()> {
        let key = digest(action, &username.to_ascii_lowercase());
        let dialect = self.pool.dialect();
        let mut tx = self.pool.begin_write().await?;
        db::query(format!(
            "DELETE FROM nuages_attempt WHERE retry_at <= {}",
            dialect.now()
        ))
        .execute(&mut *tx)
        .await?;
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
            .bind(key.as_slice())
            .execute(&mut *tx)
            .await?;
        let (count, end, now) = db::query_as::<(i64, i64, i64)>(format!(
            "SELECT attempts, retry_at, {} FROM nuages_attempt WHERE subject = ?{}",
            dialect.now(),
            dialect.for_update(),
        ))
        .bind(key.as_slice())
        .fetch_one(&mut *tx)
        .await?;
        let (next, deadline) = if now >= end {
            (1, now + i64::from(self.config.window))
        } else if count >= i64::from(self.config.attempts) {
            return Err(Error::RateLimited((end - now) as u64));
        } else {
            (count + 1, end)
        };
        db::query("UPDATE nuages_attempt SET attempts = ?, retry_at = ? WHERE subject = ?")
            .bind(next)
            .bind(deadline)
            .bind(key.as_slice())
            .execute(&mut *tx)
            .await?;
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
        "invalid_email_credentials" => (
            "이메일 주소나 비밀번호가 올바르지 않습니다.",
            "The email address or password is incorrect.",
        ),
        "invalid_email_token" => (
            "인증 링크를 사용할 수 없습니다. 다시 요청하세요.",
            "This verification link cannot be used. Request a new one.",
        ),
        "invalid_factor" => (
            "인증 앱의 새 코드 또는 사용하지 않은 복구 코드를 입력하세요.",
            "Enter a fresh authenticator code or an unused recovery code.",
        ),
        "invalid_current_password" => (
            "현재 비밀번호가 올바르지 않습니다.",
            "The current password is incorrect.",
        ),
        #[cfg(feature = "github")]
        "github_denied" => (
            "GitHub 인증을 완료할 수 없습니다. 로컬 계정으로 로그인하여 연결을 확인하세요.",
            "GitHub authorization failed. Sign in locally to check the connection.",
        ),
        #[cfg(feature = "microsoft")]
        "microsoft_denied" => (
            "Microsoft 인증을 완료할 수 없습니다. 로컬 계정으로 로그인하여 연결을 확인하세요.",
            "Microsoft authorization failed. Sign in locally to check the connection.",
        ),
        #[cfg(feature = "google")]
        "google_denied" => (
            "Google 인증을 완료할 수 없습니다. 로컬 계정으로 로그인하여 연결을 확인하세요.",
            "Google authorization failed. Sign in locally to check the connection.",
        ),
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        "github_local_mfa" | "google_local_mfa" | "microsoft_local_mfa" => (
            "직원 계정은 로컬 로그인에서 비밀번호와 추가 인증을 사용하세요.",
            "Staff accounts must sign in locally with a password and second factor.",
        ),
        "password_too_short" => ("비밀번호가 너무 짧습니다.", "The password is too short."),
        "confirmation_mismatch" => (
            "확인값이 일치하지 않습니다.",
            "The confirmation does not match.",
        ),
        "password_mismatch" => (
            "비밀번호가 일치하지 않습니다.",
            "The passwords do not match.",
        ),
        "invalid_credentials" => (
            "사용자 이름이나 비밀번호가 올바르지 않습니다.",
            "The username or password is incorrect.",
        ),
        "invalid_recovery_key" => (
            "사용할 수 없는 복구 키입니다. 가장 최근에 발급한 키를 확인하세요.",
            "This recovery key cannot be used. Check your most recently issued key.",
        ),
        "reauth_required" => (
            "로그인 수단에서 연결된 계정으로 본인 확인을 다시 진행하세요.",
            "Verify your identity again with a connected account under sign-in methods.",
        ),
        "invalid_reset_token" => (
            "유효하지 않거나 만료된 링크입니다.",
            "This reset link is invalid or has expired.",
        ),
        _ => return None,
    };
    Some(if korean { ko } else { en })
}

#[cfg(all(test, feature = "sqlite"))]
mod tests;
