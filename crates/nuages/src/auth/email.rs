//! A pending signup has no account, session or permissions. An address
//! change names an existing generation and never replaces its password.
//! Local signup and password holders require the mailbox secret and password.
//! After social reauthentication, the substitute for a missing password is
//! the exact authenticated browser that requested the new address.

use super::{Auth, Conn, Error, ResetMail, Result, Session, accounts, db, digest, token};

/// An ASCII dot-atom mailbox with a DNS-style domain. Fold ASCII case on
/// both sides to match the existing unique keys. No provider-specific aliases.
pub(super) fn canonical(value: &str) -> Result<String> {
    let value = value.trim_matches(' ');
    if !crate::mail::valid_address(value) {
        return Err(Error::field("email", "invalid_email"));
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

// Keep password-backed links byte-compatible. A different domain and
// requiring the same live session keep social change links out of both the
// ordinary signup path and the password-confirmed address change path.
fn verification_key(secret: &str, browser: Option<(&Session, &str)>) -> Result<[u8; 32]> {
    match (secret.strip_prefix("s-"), browser) {
        (Some(_), Some((session, origin))) if session.actor().is_some() => Ok(digest(
            "social-address-change",
            &serde_json::to_string(&(origin, session.token(), secret))?,
        )),
        (Some(_), _) => Err(invalid_link()),
        (None, _) => Ok(digest("email-proof", secret)),
    }
}

enum Request<'a> {
    Signup {
        username: String,
        hash: String,
    },
    Change {
        id: i64,
        version: i64,
        browser: Option<&'a Session>,
    },
}

struct Proof {
    key: [u8; 32],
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
        self.request_email_signup_with(username, email, password, password_confirm, None)
            .await
    }

    pub(crate) async fn request_email_signup_with(
        &self,
        username: &str,
        email: &str,
        password: &str,
        password_confirm: &str,
        text: Option<super::LinkText>,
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
        let delivery = self.reserve_mail()?;
        self.attempt("signup-address", &address).await?;
        let hash = self.passwords.hash(password).await?;
        let mut tx = self.pool.begin_write().await?;
        let request = Request::Signup { username, hash };
        let mail = match self.issue_email(&mut tx, request, address).await {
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
        delivery.deliver(mail, text).await
    }

    /// A live session plus the current password authorizes a change request.
    /// The current address remains usable until the new one is confirmed.
    pub async fn request_email_change(
        &self,
        session: &Session,
        email: &str,
        password: &str,
    ) -> Result<()> {
        self.request_email_change_with(session, email, Some(password), None)
            .await
    }

    pub(crate) async fn request_email_change_with(
        &self,
        session: &Session,
        email: &str,
        password: Option<&str>,
        text: Option<super::LinkText>,
    ) -> Result<()> {
        if !self.config.verification_enabled() {
            return Err(Error::Forbidden);
        }
        let id = session.actor().ok_or(Error::LoginRequired)?.id;
        let address = canonical(email)?;
        if let Some(password) = password {
            self.verify_current_password(id, password).await?;
        } else if !self.config.social_access_enabled() {
            return Err(Error::field("password", "required"));
        }
        let delivery = self.reserve_mail()?;
        self.attempt("change-address", &address).await?;
        let mut tx = self.pool.begin_write().await?;
        if password.is_some() {
            self.actor_on(&mut tx, session).await?;
        } else {
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            self.access(&self.config.origin, session)
                .authorize_address_change(&mut tx)
                .await?;
            #[cfg(not(any(feature = "github", feature = "google", feature = "microsoft")))]
            return Err(Error::field("password", "required"));
        }
        let version = self
            .lock_active(&mut tx, id)
            .await?
            .ok_or(Error::LoginRequired)?;
        let request = Request::Change {
            id,
            version,
            browser: password.is_none().then_some(session),
        };
        let mail = self.issue_email(&mut tx, request, address).await?;
        if mail.is_some() {
            accounts::audit(&mut tx, Some(id), None, None, "login.address_requested").await?;
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        delivery.deliver(mail, text).await
    }

    async fn issue_email(
        &self,
        conn: &mut Conn,
        request: Request<'_>,
        address: String,
    ) -> Result<Option<ResetMail>> {
        let now = conn.dialect().now();
        db::query(format!(
            "DELETE FROM nuages_email_proof WHERE expires_at <= {now}"
        ))
        .execute(&mut *conn)
        .await?;
        let taken = self.login_id(conn, &address, false).await?.is_some();
        let (slot, id, version, name, hash, browser) = match request {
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
                    None,
                )
            }
            Request::Change {
                id,
                version,
                browser,
            } => {
                if taken {
                    self.cancel_email_change(conn, id).await?;
                    return Ok(None);
                }
                (
                    change_slot(id),
                    Some(id),
                    Some(version),
                    None,
                    None,
                    browser,
                )
            }
        };
        cancel(conn, slot).await?;
        let secret = if browser.is_some() {
            format!("s-{}", token()?)
        } else {
            token()?
        };
        let key = verification_key(&secret, browser.map(|s| (s, self.config.origin.as_str())))?;
        db::query(format!(
            "INSERT INTO nuages_email_proof
             (slot, token_hash, user_id, auth_version, username, password_hash, address, expires_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, {now} + ?)"
        ))
        .bind(slot.as_slice())
        .bind(key.as_slice())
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
        Ok(Some(ResetMail::new(
            address,
            secret,
            &self.config.origin,
            path,
            true,
        )))
    }

    async fn proof(&self, secret: &str, browser: Option<(&Session, &str)>) -> Result<Proof> {
        let raw = secret.strip_prefix("s-").unwrap_or(secret);
        if !self.config.verification_enabled()
            || raw.len() != 64
            || !raw.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid_link());
        }
        let key = verification_key(secret, browser)?;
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
            .bind(key.as_slice())
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(invalid_link)?;
        if id.is_none() && !self.config.signup_enabled() {
            return Err(invalid_link());
        }
        if secret.starts_with("s-")
            && (!self.config.social_access_enabled()
                || id.is_none()
                || browser.and_then(|(s, _)| s.actor()).map(|a| a.id) != id
                || hash != super::credentials::NO_PASSWORD)
        {
            return Err(invalid_link());
        }
        Ok(Proof {
            key,
            id,
            version,
            username,
            address,
            hash,
        })
    }

    pub(crate) async fn email_token_kind(
        &self,
        secret: &str,
        session: &Session,
        origin: &str,
    ) -> Result<(bool, bool)> {
        let proof = self.proof(secret, Some((session, origin))).await?;
        Ok((secret.starts_with("s-"), proof.id.is_none()))
    }

    /// Consume one ownership proof. This never signs in the browser. A
    /// successful address change revokes all sessions and reset links.
    pub async fn confirm_email(&self, token: &str, password: &str) -> Result<()> {
        self.confirm_email_for(token, Some(password), None, None)
            .await
            .map(drop)
    }

    pub(crate) async fn confirm_email_profile_for(
        &self,
        token: &str,
        password: Option<&str>,
        browser: Option<(&Session, &str)>,
        ctx: &crate::Context,
        fields: &crate::input::Fields,
    ) -> Result<i64> {
        self.confirm_email_for(token, password, browser, Some((ctx, fields)))
            .await
    }

    async fn confirm_email_for(
        &self,
        token: &str,
        password: Option<&str>,
        browser: Option<(&Session, &str)>,
        input: Option<(&crate::Context, &crate::input::Fields)>,
    ) -> Result<i64> {
        let proof = self.proof(token, browser).await?;
        let profile = if proof.id.is_none() {
            self.prepare_profile(input)?
        } else {
            if input.is_some_and(|(_, fields)| !fields.is_empty()) {
                return Err(Error::Invalid("unexpected profile on address change"));
            }
            None
        };
        let bound = token.starts_with("s-");
        self.attempt("confirm-address", token).await?;
        let replacement = match (bound, password) {
            (false, Some(password)) => self
                .passwords
                .verify(password, Some(proof.hash.clone()), proof.id.is_none())
                .await
                .map_err(|err| match err {
                    Error::Validation(_) => Error::field("password", "invalid_current_password"),
                    other => other,
                })?,
            (true, None) => None,
            (false, None) => return Err(Error::field("password", "required")),
            (true, Some(_)) => return Err(Error::Invalid("unexpected password")),
        };
        let mut tx = self.pool.begin_write().await?;
        if bound {
            let (session, _) = browser.ok_or_else(invalid_link)?;
            self.actor_on(&mut tx, session).await?;
        }
        if let Some(id) = proof.id
            && self.lock_active(&mut tx, id).await? != proof.version
        {
            return Err(invalid_link());
        }
        let key = proof.key;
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
            let (id, new_actor) = if let Some(id) = proof.id {
                (id, None)
            } else {
                self.config
                    .check_password(password.ok_or_else(invalid_link)?, None)?;
                let username = proof.username.ok_or(Error::Storage)?;
                let hash = replacement.unwrap_or(proof.hash);
                let actor = self.insert_user(&mut tx, username, hash, "signup").await?;
                (actor.id, Some(actor))
            };
            let event = self.bind_verified(&mut tx, id, &proof.address).await?;
            Ok((id, new_actor, event))
        }
        .await;
        match result {
            Ok((id, new_actor, event)) => {
                // A profile collision must leave the proof usable. Only a
                // duplicate account or email can invalidate it below.
                if let Some(actor) = new_actor {
                    super::profile::finish(tx, &actor, profile).await?;
                } else {
                    tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                }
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
