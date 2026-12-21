//! A pending signup has no account, session or permissions. An address
//! change names an existing generation and never replaces its password.
//! Both require the mailbox secret and the password before binding.

use super::{Auth, Conn, Error, ResetMail, Result, Session, accounts, db, digest, token};

/// An ASCII dot-atom mailbox with a DNS-style domain. Fold ASCII case on
/// both sides to match the existing unique keys. No provider-specific aliases.
pub(super) fn canonical(value: &str) -> Result<String> {
    let invalid = || Error::field("email", "invalid_email");
    let value = value.trim_matches(' ');
    let (local, domain) = value.split_once('@').ok_or_else(invalid)?;
    if value.len() > 254
        || local.len() > 64
        || local.split('.').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_\x60{|}~".contains(&b))
        })
        || !domain.contains('.')
        || domain.split('.').any(|part| {
            part.is_empty()
                || part.len() > 63
                || part.starts_with('-')
                || part.ends_with('-')
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(invalid());
    }
    Ok(value.to_ascii_lowercase())
}

fn invalid_link() -> Error {
    Error::field("token", "invalid_email_token")
}

fn change_slot(id: i64) -> [u8; 32] {
    digest("change-slot", &id.to_string())
}

fn signup_slot(email: &str) -> [u8; 32] {
    digest("signup-slot", email)
}

async fn cancel(conn: &mut Conn, slot: [u8; 32]) -> Result<()> {
    db::query("DELETE FROM nuages_email_proof WHERE slot = ?")
        .bind(slot.as_slice())
        .execute(conn)
        .await?;
    Ok(())
}

enum Request {
    Signup { username: String, hash: String },
    Change { id: i64, version: i64 },
}

struct Proof {
    id: Option<i64>,
    version: Option<i64>,
    username: Option<String>,
    address: String,
    hash: String,
}

impl Auth {
    pub(super) fn login_name(&self, identifier: &str) -> String {
        if self.config.email_login() {
            identifier.trim_matches(' ').to_ascii_lowercase()
        } else {
            (self.config.identifier)(identifier)
        }
    }

    pub(super) async fn cancel_email_signup(&self, conn: &mut Conn, address: &str) -> Result<()> {
        cancel(conn, signup_slot(address)).await
    }

    pub(super) async fn cancel_email_change(&self, conn: &mut Conn, id: i64) -> Result<()> {
        cancel(conn, change_slot(id)).await
    }

    /// Request a verified signup. The public outcome is identical for an
    /// unavailable username or address. Repeating the request replaces the
    /// previous link for that address, without reserving either identifier.
    pub async fn request_email_signup(
        &self,
        username: &str,
        email: &str,
        password: &str,
        password_confirm: &str,
    ) -> Result<()> {
        self.request_email_signup_from(username, email, password, password_confirm, "")
            .await
    }

    pub(crate) async fn request_email_signup_from(
        &self,
        username: &str,
        email: &str,
        password: &str,
        password_confirm: &str,
        origin: &str,
    ) -> Result<()> {
        if !self.config.signup_enabled() || !self.config.verification_enabled() {
            return Err(Error::Forbidden);
        }
        let username = (self.config.identifier)(username);
        if !accounts::valid_name(&username) || username.contains('@') {
            return Err(Error::field("username", "invalid_username"));
        }
        let address = canonical(email)?;
        let confirmation = self
            .config
            .confirmation_required()
            .then_some(password_confirm);
        self.config.check_password(password, confirmation)?;
        self.attempt("signup-address", &address).await?;
        let hash = self.passwords.hash(password).await?;
        let mut tx = self.pool.begin_write().await?;
        let request = Request::Signup { username, hash };
        let mail = match self.issue_email(&mut tx, request, address, origin).await {
            Ok(mail) => {
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                mail
            }
            // A concurrent submission may win the same pending slot.
            Err(Error::Duplicate) => {
                tx.rollback().await?;
                None
            }
            Err(error) => return Err(error),
        };
        self.mailbox
            .as_ref()
            .ok_or(Error::Forbidden)?
            .deliver(mail)
            .await
    }

    /// A live session plus the current password authorizes a change request.
    /// The current address remains usable until the new one is confirmed.
    pub async fn request_email_change(
        &self,
        session: &Session,
        email: &str,
        password: &str,
    ) -> Result<()> {
        self.request_email_change_from(session, email, password, "")
            .await
    }

    pub(crate) async fn request_email_change_from(
        &self,
        session: &Session,
        email: &str,
        password: &str,
        origin: &str,
    ) -> Result<()> {
        if !self.config.verification_enabled() {
            return Err(Error::Forbidden);
        }
        let id = session.actor().ok_or(Error::LoginRequired)?.id;
        let address = canonical(email)?;
        self.attempt("change-owner", &id.to_string()).await?;
        let hash = db::query_scalar::<String>(
            self.users
                .sql("SELECT password_hash FROM nuages_user WHERE id = ? AND active = 1"),
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        self.passwords
            .verify(password, hash)
            .await
            .map_err(|e| match e {
                Error::Validation(_) => Error::field("password", "invalid_current_password"),
                other => other,
            })?;
        self.attempt("change-address", &address).await?;
        let mut tx = self.pool.begin_write().await?;
        self.actor_on(&mut tx, session).await?;
        let version = self
            .lock_active(&mut tx, id)
            .await?
            .ok_or(Error::LoginRequired)?;
        let request = Request::Change { id, version };
        let mail = self.issue_email(&mut tx, request, address, origin).await?;
        if mail.is_some() {
            accounts::audit(&mut tx, Some(id), None, None, "login.address_requested").await?;
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        self.mailbox
            .as_ref()
            .ok_or(Error::Forbidden)?
            .deliver(mail)
            .await
    }

    async fn issue_email(
        &self,
        conn: &mut Conn,
        request: Request,
        address: String,
        origin: &str,
    ) -> Result<Option<ResetMail>> {
        let now = conn.dialect().now();
        db::query(format!(
            "DELETE FROM nuages_email_proof WHERE expires_at <= {now}"
        ))
        .execute(&mut *conn)
        .await?;
        let taken = self.login_id(conn, &address, false).await?.is_some();
        let (slot, id, version, name, hash) = match request {
            Request::Signup { username, hash } => {
                let exists = self.lookup_id(conn, &username, false).await?.is_some();
                if exists || taken {
                    return Ok(None);
                }
                (
                    signup_slot(&address),
                    None,
                    None,
                    Some(username),
                    Some(hash),
                )
            }
            Request::Change { id, version } => {
                if taken {
                    self.cancel_email_change(conn, id).await?;
                    return Ok(None);
                }
                (change_slot(id), Some(id), Some(version), None, None)
            }
        };
        cancel(conn, slot).await?;
        let secret = token()?;
        db::query(format!(
            "INSERT INTO nuages_email_proof
             (slot, token_hash, user_id, auth_version, username, password_hash, address, expires_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, {now} + ?)"
        ))
        .bind(slot.as_slice())
        .bind(digest("email-proof", &secret).as_slice())
        .bind(id)
        .bind(version)
        .bind(name)
        .bind(hash)
        .bind(&address)
        .bind(i64::from(self.config.reset_ttl))
        .execute(conn)
        .await?;
        let path = self
            .config
            .verification_url
            .as_deref()
            .unwrap_or(super::VERIFY_PATH);
        Ok(Some(ResetMail::new(address, secret, origin, path, true)))
    }

    async fn proof(&self, secret: &str) -> Result<Proof> {
        if !self.config.verification_enabled()
            || secret.len() != 64
            || !secret.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid_link());
        }
        let (id, version, username, address, hash) =
            db::query_as::<(Option<i64>, Option<i64>, Option<String>, String, String)>(format!(
                "SELECT p.user_id, p.auth_version, p.username, p.address,
                    COALESCE(p.password_hash, u.password_hash)
             FROM nuages_email_proof p LEFT JOIN {} u ON u.id = p.user_id
             WHERE p.token_hash = ? AND p.expires_at > {}
               AND (p.user_id IS NULL OR (u.active = 1 AND p.auth_version = u.auth_version))",
                self.users.name(),
                self.pool.dialect().now()
            ))
            .bind(digest("email-proof", secret).as_slice())
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(invalid_link)?;
        if id.is_none() && !self.config.signup_enabled() {
            return Err(invalid_link());
        }
        Ok(Proof {
            id,
            version,
            username,
            address,
            hash,
        })
    }

    pub(crate) async fn check_email_token(&self, secret: &str) -> Result<()> {
        self.proof(secret).await.map(drop)
    }

    /// Consume one ownership proof. This never signs in the browser. A
    /// successful address change revokes all sessions and reset links.
    pub async fn confirm_email(&self, token: &str, password: &str) -> Result<()> {
        self.confirm_email_for(token, password).await.map(drop)
    }

    pub(crate) async fn confirm_email_for(&self, token: &str, password: &str) -> Result<i64> {
        let proof = self.proof(token).await?;
        self.attempt("confirm-address", token).await?;
        let replacement = self
            .passwords
            .verify(password, Some(proof.hash.clone()))
            .await
            .map_err(|err| match err {
                Error::Validation(_) => Error::field("password", "invalid_current_password"),
                other => other,
            })?;
        let mut tx = self.pool.begin_write().await?;
        if let Some(id) = proof.id
            && self.lock_active(&mut tx, id).await? != proof.version
        {
            return Err(invalid_link());
        }
        let key = digest("email-proof", token);
        let consumed = db::query(format!(
            "DELETE FROM nuages_email_proof WHERE token_hash = ? AND expires_at > {}",
            tx.dialect().now()
        ))
        .bind(key.as_slice())
        .execute(&mut *tx)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(invalid_link());
        }
        let result = async {
            let id = if let Some(id) = proof.id {
                id
            } else {
                self.config.check_password(password, None)?;
                let username = proof.username.ok_or(Error::Storage)?;
                let hash = replacement.unwrap_or(proof.hash);
                self.insert_user(&mut tx, username, hash, "signup")
                    .await?
                    .id
            };
            let event = self.bind_verified(&mut tx, id, &proof.address).await?;
            Ok((id, event))
        }
        .await;
        match result {
            Ok((id, event)) => {
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                if let Some(event) = event {
                    event.committed();
                }
                Ok(id)
            }
            Err(Error::Duplicate) => {
                // The namespace may have changed while the mail was in
                // transit. Never let this proof attach to the winner.
                tx.rollback().await?;
                db::query("DELETE FROM nuages_email_proof WHERE token_hash = ?")
                    .bind(key.as_slice())
                    .execute(&self.pool)
                    .await?;
                Err(invalid_link())
            }
            Err(other) => Err(other),
        }
    }
}
