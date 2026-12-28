use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{Auth, Error, Result, accounts, db, digest, random_bytes, token};
use crate::mail::{DeliveryError, Mail, Mailer};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

/// Only presentation data crosses the request / account-service boundary.
/// The recipient and the complete URL always come from the account service.
pub(crate) struct LinkText {
    pub subject: String,
    pub body: String,
}

/// Development mailbox contents are sensitive. Deliberately no Debug,
/// Serialize, web route or logging implementation.
pub struct ResetMail {
    pub to: String,
    pub token: String,
    confirm_url: String,
    verification: bool,
    text: Option<LinkText>,
    pub(super) provider: Option<&'static str>,
}

impl ResetMail {
    pub(super) fn new(
        to: String,
        token: String,
        origin: &str,
        path: &str,
        verification: bool,
    ) -> Self {
        let confirm_url = if path.starts_with('/') {
            format!("{origin}{path}")
        } else {
            path.to_owned()
        };
        Self {
            to,
            token,
            confirm_url,
            verification,
            provider: None,
            text: None,
        }
    }

    /// True for address ownership, false for password recovery.
    pub fn is_verification(&self) -> bool {
        self.verification
    }

    /// The actual destination supplied to the configured delivery mechanism.
    pub fn url(&self) -> String {
        self.link(&self.confirm_url)
    }

    /// Preview the actual subject in the private development mailbox.
    pub fn subject(&self) -> &str {
        if let Some(text) = &self.text {
            &text.subject
        } else if self.verification {
            "Verify your email address"
        } else {
            "Reset your password"
        }
    }

    /// Sensitive plain text, including the single-use link. Never log it.
    pub fn text(&self) -> String {
        if let Some(text) = &self.text {
            return text.body.replace("{link}", &self.url());
        }
        format!(
            "{} using the link below. You can use it once.\n\n{}\n\nIf you did not request this, ignore this email.",
            self.subject(),
            self.url()
        )
    }

    fn into_message(self) -> Result<Mail> {
        let text = self.text();
        let subject = self.subject().to_owned();
        Mail::new(self.to, subject, text)
    }

    pub fn link(&self, confirm_url: &str) -> String {
        let mut link = format!("{confirm_url}?token={}", self.token);
        if let Some(provider) = self.provider {
            link.push_str("&provider=");
            link.push_str(provider);
        }
        link
    }
}

#[derive(Clone)]
pub(super) enum MailboxConfig {
    Memory,
    Directory(PathBuf),
    Mailer(Mailer),
}

#[cfg(feature = "sqlite")]
impl super::Accounts {
    pub(crate) fn check_test_delivery(&self) -> Result<()> {
        match &self.mailbox {
            None | Some(MailboxConfig::Memory) => Ok(()),
            Some(MailboxConfig::Mailer(mailer)) if mailer.is_local() => Ok(()),
            _ => Err(Error::Schema(
                "App::test requires in-memory account mail. Use Accounts::local_mailbox()".into(),
            )),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MailState {
    Active,
    Draining,
    Aborted,
}

#[derive(Clone)]
pub(super) enum Mailbox {
    Memory(Arc<Mutex<VecDeque<ResetMail>>>),
    Directory(PathBuf),
    Mailer {
        mailer: Mailer,
        slots: Arc<Semaphore>,
        draining: watch::Sender<MailState>,
    },
}

impl Mailbox {
    pub fn open(config: &MailboxConfig, capacity: u16) -> Result<Self> {
        match config {
            MailboxConfig::Memory => Ok(Self::Memory(Default::default())),
            MailboxConfig::Mailer(mailer) => Ok(Self::Mailer {
                mailer: mailer.clone(),
                slots: Arc::new(Semaphore::new(usize::from(capacity))),
                draining: watch::channel(MailState::Active).0,
            }),
            MailboxConfig::Directory(dir) => {
                private_directory(dir)?;
                Ok(Self::Directory(dir.clone()))
            }
        }
    }
}

/// Reserve before looking up a recipient or replacing their proof. Holding a
/// slot across the commit also lets graceful shutdown wait for every handoff.
pub(super) struct PendingMail<'a> {
    mailbox: &'a Mailbox,
    slot: Option<OwnedSemaphorePermit>,
}

impl PendingMail<'_> {
    pub(super) async fn deliver(
        self,
        mut mail: Option<ResetMail>,
        text: Option<LinkText>,
    ) -> Result<()> {
        if let Some(message) = &mut mail {
            message.text = text;
        }
        match self.mailbox {
            Mailbox::Memory(queue) => {
                if let Some(mail) = mail {
                    queue.lock().map_err(|_| Error::Internal)?.push_back(mail);
                }
                Ok(())
            }
            Mailbox::Directory(dir) => {
                let dir = dir.clone();
                tokio::task::spawn_blocking(move || write_mail(&dir, mail))
                    .await
                    .map_err(|_| Error::Internal)?
            }
            Mailbox::Mailer {
                mailer, draining, ..
            } => {
                let mailer = mailer.clone();
                let window = mailer.delivery_window();
                let send = async move {
                    let Some(mail) = mail else { return };
                    // Existing username-mode databases can have addresses
                    // unsupported by the transport. Fail closed without
                    // disclosing account existence or including the address.
                    let result = match mail.into_message() {
                        Ok(message) => mailer.send(message).await,
                        Err(_) => Err(DeliveryError::Permanent),
                    };
                    if let Err(outcome) = result {
                        crate::operations::log::mail_failure(outcome);
                    }
                };
                if let Some(slot) = self.slot {
                    // Keep SMTP latency and rejection out of public responses.
                    // Do not persist credentials, enqueue retries or mint new
                    // links. A late arrival still needs the current DB proof.
                    // Public admission must not identify the recipient. Real
                    // and empty deliveries occupy one full delivery window.
                    // Shutdown waits for in-flight I/O, not the padding.
                    let deadline = tokio::time::Instant::now() + window;
                    let mut closing = draining.subscribe();
                    tokio::spawn(async move {
                        let _slot = slot;
                        tokio::select! {
                            biased;
                            // Only explicit forced shutdown interrupts a handoff.
                            // Losing the last sender is not an abort signal.
                            Ok(_) = closing.wait_for(|state| *state == MailState::Aborted) => {
                                crate::operations::log::mail_failure(DeliveryError::Unknown);
                                return;
                            }
                            result = tokio::time::timeout_at(deadline, send) => {
                                if result.is_err() {
                                    crate::operations::log::mail_failure(DeliveryError::Unknown);
                                }
                            }
                        }
                        tokio::select! {
                            _=tokio::time::sleep_until(deadline)=>{},
                            _=closing.wait_for(|state| *state != MailState::Active)=>{},
                        }
                    });
                } else {
                    send.await;
                }
                Ok(())
            }
        }
    }
}

impl Auth {
    pub(super) fn reserve_mail(&self) -> Result<PendingMail<'_>> {
        let mailbox = self.mailbox.as_ref().ok_or(Error::Forbidden)?;
        let slot = match mailbox {
            Mailbox::Mailer { draining, .. } if *draining.borrow() != MailState::Active => {
                return Err(Error::Unavailable);
            }
            Mailbox::Mailer { mailer, slots, .. } if !mailer.is_local() => Some(
                slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| Error::Unavailable)?,
            ),
            _ => None,
        };
        Ok(PendingMail { mailbox, slot })
    }

    pub(crate) fn abort_mail(&self) {
        if let Some(Mailbox::Mailer {
            slots, draining, ..
        }) = &self.mailbox
        {
            draining.send_replace(MailState::Aborted);
            slots.close();
        }
    }

    pub(crate) async fn close_mail(&self) {
        if let Some(Mailbox::Mailer {
            slots, draining, ..
        }) = &self.mailbox
        {
            draining.send_replace(MailState::Draining);
            if let Ok(_all) = slots
                .acquire_many(u32::from(self.config.mail_capacity))
                .await
            {
                slots.close();
            }
        }
    }
}

#[cfg(unix)]
fn private_directory(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Schema(
            "local mailbox needs a private directory (0700)".into(),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn private_directory(_: &Path) -> Result<()> {
    Err(Error::Schema(
        "the private file mailbox requires Unix permissions".into(),
    ))
}

fn write_mail(dir: &Path, mail: Option<ResetMail>) -> Result<()> {
    // Exercise the same private storage path even for an unknown recipient.
    // Only publish a real message, after the reset transaction has committed.
    private_directory(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let prefix = if mail.as_ref().is_some_and(ResetMail::is_verification) {
        "verify"
    } else {
        "reset"
    };
    let target = dir.join(format!(
        "{prefix}-{}.txt",
        hex::encode(random_bytes::<16>()?)
    ));
    if let Some(mail) = &mail {
        if mail.text.is_some() {
            writeln!(
                file,
                "To: {}\nSubject: {}\n\n{}",
                mail.to,
                mail.subject(),
                mail.text()
            )?;
        } else {
            writeln!(file, "To: {}\n\n{}", mail.to, mail.url())?;
        }
    }
    file.flush()?;
    if mail.is_some() {
        file.persist_noclobber(target)
            .map_err(|e| Error::Io(e.error))?;
    }
    Ok(())
}

pub(super) fn valid_reset_url(url: &str) -> bool {
    if url.starts_with("//")
        || url.contains(['?', '#', '\\'])
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let Ok(uri) = url.parse::<axum::http::Uri>() else {
        return false;
    };
    if uri.path().split('%').skip(1).any(|s| {
        !s.as_bytes()
            .get(..2)
            .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
    }) {
        return false;
    }
    let Some(authority) = uri.authority() else {
        return uri.scheme().is_none() && url.starts_with('/');
    };
    if authority.as_str().contains('@') {
        return false;
    }
    let host = authority.host();
    if authority.as_str() != host && authority.port_u16().is_none_or(|port| port == 0) {
        return false;
    }
    let valid_host = if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        ip.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    };
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    valid_host && (uri.scheme_str() == Some("https") || (uri.scheme_str() == Some("http") && local))
}

fn invalid_link() -> Error {
    Error::field("token", "invalid_reset_token")
}

impl Auth {
    fn recovery_digest(&self, token: &str) -> [u8; 32] {
        let purpose = if self.config.email_login() {
            "email-recovery"
        } else {
            "recovery"
        };
        digest(purpose, token)
    }

    /// Read messages from the in-process development mailbox. File mailboxes
    /// are consumed directly from the configured private directory.
    pub fn take_mail(&self) -> Option<ResetMail> {
        let Mailbox::Memory(queue) = self.mailbox.as_ref()? else {
            return None;
        };
        queue
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .pop_front()
    }

    #[cfg(feature = "sqlite")]
    pub(crate) fn drain_test_mail(&self) -> Result<Vec<ResetMail>> {
        let Some(Mailbox::Memory(queue)) = &self.mailbox else {
            return Err(Error::Invalid(
                "test account mail requires an enabled Accounts::local_mailbox",
            ));
        };
        let mut queue = queue.lock().map_err(|_| Error::Internal)?;
        Ok(queue.drain(..).collect())
    }

    /// Always return the same public outcome for unknown, suspended and
    /// unverified accounts. This never accepts an override recipient.
    pub async fn request_reset(&self, identifier: &str) -> Result<()> {
        self.request_reset_with(identifier, None).await
    }

    pub(crate) async fn request_reset_with(
        &self,
        identifier: &str,
        text: Option<LinkText>,
    ) -> Result<()> {
        if !self.config.recovery_enabled() {
            return Err(Error::Forbidden);
        }
        let delivery = self.reserve_mail()?;
        let name = self.login_name(identifier);
        self.attempt("reset-request", &name).await?;
        let secret = token()?;
        let mut tx = self.pool.begin_write().await?;
        let id = self.login_id(&mut tx, &name, true).await?;
        let recipient: Option<String> = db::query_scalar::<String>(self.users.sql(
            "SELECT verified_email FROM nuages_user
             WHERE id = ? AND active = 1 AND verified_email IS NOT NULL",
        ))
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        // The user lock serializes replacement with other requests, address
        // changes and confirmation. A missing user binds NULL and changes no row.
        db::query("DELETE FROM nuages_reset WHERE user_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        db::query(format!(
            "INSERT INTO nuages_reset (user_id, token_hash, expires_at)
             SELECT id, ?, {} + ? FROM {}
             WHERE id = ? AND active = 1 AND verified_email IS NOT NULL",
            tx.dialect().now(),
            self.users.name(),
        ))
        .bind(self.recovery_digest(&secret).as_slice())
        .bind(i64::from(self.config.reset_ttl))
        .bind(id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        let url = self
            .config
            .reset_url
            .as_deref()
            .unwrap_or(super::CONFIRM_PATH);
        let mail = recipient.map(|to| ResetMail::new(to, secret, &self.config.origin, url, false));
        delivery.deliver(mail, text).await
    }

    /// Check a GET link without consuming it or disclosing any account data.
    pub(crate) async fn check_reset_token(&self, token: &str) -> Result<()> {
        self.reset_account(token).await.map(|_| ())
    }

    async fn reset_account(&self, token: &str) -> Result<i64> {
        if !self.config.recovery_enabled()
            || token.len() != 64
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid_link());
        }
        db::query_scalar::<i64>(format!(
            "SELECT r.user_id FROM nuages_reset r JOIN {} u ON u.id = r.user_id
             WHERE r.token_hash = ? AND r.expires_at > {}
             AND u.active = 1 AND u.verified_email IS NOT NULL",
            self.users.name(),
            self.pool.dialect().now(),
        ))
        .bind(self.recovery_digest(token).as_slice())
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(invalid_link)
    }

    pub async fn reset_password(
        &self,
        token: &str,
        password: &str,
        password_confirm: &str,
    ) -> Result<()> {
        self.reset_password_for(token, password, password_confirm)
            .await
            .map(|_| ())
    }

    pub(crate) async fn reset_password_for(
        &self,
        token: &str,
        password: &str,
        password_confirm: &str,
    ) -> Result<i64> {
        if !self.config.recovery_enabled() {
            return Err(Error::Forbidden);
        }
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid_link());
        }
        self.attempt("reset-confirm", token).await?;
        self.config
            .check_password(password, Some(password_confirm))?;
        // Do not spend Argon2 resources on arbitrary submitted tokens.
        // Consumption inside the transaction is authoritative.
        let id = self.reset_account(token).await?;
        let hash = self.passwords.hash(password).await?;
        let mut tx = self.pool.begin_write().await?;
        self.lock_active(&mut tx, id)
            .await?
            .ok_or_else(invalid_link)?;
        let consumed = db::query(format!(
            "DELETE FROM nuages_reset WHERE user_id = ? AND token_hash = ? AND expires_at > {}",
            tx.dialect().now()
        ))
        .bind(id)
        .bind(self.recovery_digest(token).as_slice())
        .execute(&mut *tx)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(invalid_link());
        }
        let event = if self.has_password_on(&mut tx, id).await? {
            let result = db::query(self.users.sql(
                "UPDATE nuages_user SET password_hash = ?
                 WHERE id = ? AND active = 1 AND verified_email IS NOT NULL",
            ))
            .bind(hash)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            if result.rows_affected() != 1 {
                return Err(invalid_link());
            }
            self.invalidate(&mut tx, id).await?;
            accounts::audit(&mut tx, Some(id), None, None, "password.reset").await?
        } else {
            // A first password needs the same one-use mailbox proof. Neither
            // path issues a session or changes a staff authenticator.
            if self.verified_address_on(&mut tx, id).await?.is_none() {
                return Err(invalid_link());
            }
            self.install_password_on(&mut tx, id, &hash).await?
        };
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(id)
    }
}
