use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use super::{Auth, Error, Result, accounts, digest, random_bytes, token};

/// Development mailbox contents are sensitive. Deliberately no Debug,
/// Serialize, web route or logging implementation.
pub struct ResetMail {
    pub to: String,
    pub token: String,
    confirm_url: String,
}

impl ResetMail {
    /// The actual destination supplied to both local delivery mechanisms.
    pub fn url(&self) -> String {
        self.link(&self.confirm_url)
    }

    pub fn link(&self, confirm_url: &str) -> String {
        format!("{confirm_url}?token={}", self.token)
    }
}

#[derive(Clone)]
pub(super) enum MailboxConfig {
    Memory,
    Directory(PathBuf),
}

#[derive(Clone)]
pub(super) enum Mailbox {
    Memory(Arc<Mutex<VecDeque<ResetMail>>>),
    Directory(PathBuf),
}

impl Mailbox {
    pub fn open(config: &MailboxConfig) -> Result<Self> {
        match config {
            MailboxConfig::Memory => Ok(Self::Memory(Default::default())),
            MailboxConfig::Directory(dir) => {
                private_directory(dir)?;
                Ok(Self::Directory(dir.clone()))
            }
        }
    }

    async fn deliver(&self, mail: Option<ResetMail>) -> Result<()> {
        match self {
            Self::Memory(queue) => {
                if let Some(mail) = mail {
                    queue.lock().map_err(|_| Error::Internal)?.push_back(mail);
                }
                Ok(())
            }
            Self::Directory(dir) => {
                let dir = dir.clone();
                tokio::task::spawn_blocking(move || write_mail(&dir, mail))
                    .await
                    .map_err(|_| Error::Internal)?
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
    let target = dir.join(format!("reset-{}.txt", hex::encode(random_bytes::<16>()?)));
    if let Some(mail) = &mail {
        writeln!(file, "To: {}\n\n{}", mail.to, mail.url())?;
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

    /// Always return the same public outcome for unknown, suspended and
    /// unverified accounts. Only a local administrator can provision an address.
    pub async fn request_reset(&self, username: &str) -> Result<()> {
        self.request_reset_from(username, "").await
    }

    /// The configured application origin is trusted. Never use the inbound Host.
    pub(crate) async fn request_reset_from(&self, username: &str, origin: &str) -> Result<()> {
        let mailbox = self.mailbox.as_ref().ok_or(Error::Forbidden)?;
        let name = (self.config.identifier)(username);
        self.attempt("reset-request", &name).await?;
        let secret = token()?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let recipient: Option<String> = sqlx::query_scalar(self.users.sql(
            "SELECT verified_email FROM nuages_user
             WHERE username = ? AND active = 1 AND verified_email IS NOT NULL",
        ))
        .bind(&name)
        .fetch_optional(&mut *tx)
        .await?;
        // A later request supersedes the previous link. No raw secret is
        // stored in the database, in audit events or in an outbox.
        sqlx::query(self.users.sql(
            "INSERT INTO nuages_reset (user_id, token_hash, expires_at)
             SELECT id, ?, unixepoch() + ? FROM nuages_user
             WHERE username = ? AND active = 1 AND verified_email IS NOT NULL
             ON CONFLICT(user_id) DO UPDATE SET token_hash = excluded.token_hash,
             expires_at = excluded.expires_at",
        ))
        .bind(digest("recovery", &secret).as_slice())
        .bind(i64::from(self.config.reset_ttl))
        .bind(&name)
        .execute(&mut *tx)
        .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        let url = self
            .config
            .reset_url
            .as_deref()
            .unwrap_or(super::CONFIRM_PATH);
        let confirm_url = if url.starts_with('/') {
            format!("{origin}{url}")
        } else {
            url.to_owned()
        };
        let mail = recipient.map(|to| ResetMail {
            to,
            token: secret,
            confirm_url,
        });
        mailbox.deliver(mail).await
    }

    /// Check a GET link without consuming it or disclosing any account data.
    pub(crate) async fn check_reset_token(&self, token: &str) -> Result<()> {
        if !self.config.recovery_enabled()
            || token.len() != 64
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid_link());
        }
        let valid: bool = sqlx::query_scalar(self.users.sql(
            "SELECT EXISTS (SELECT 1 FROM nuages_reset r JOIN nuages_user u ON u.id = r.user_id
             WHERE r.token_hash = ? AND r.expires_at > unixepoch()
             AND u.active = 1 AND u.verified_email IS NOT NULL)",
        ))
        .bind(digest("recovery", token).as_slice())
        .fetch_one(&self.pool)
        .await?;
        if valid { Ok(()) } else { Err(invalid_link()) }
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
        self.check_reset_token(token).await?;
        let key = digest("recovery", token);
        let hash = self.passwords.hash(password).await?;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let id = sqlx::query_scalar::<_, i64>(
            "DELETE FROM nuages_reset WHERE token_hash = ? AND expires_at > unixepoch() RETURNING user_id",
        )
        .bind(key.as_slice())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(invalid_link)?;
        let result = sqlx::query(self.users.sql(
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
        accounts::audit(&mut tx, Some(id), None, None, "password.reset").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(id)
    }
}
