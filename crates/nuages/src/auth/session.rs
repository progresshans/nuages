mod values;
pub use values::SessionKey;

use subtle::ConstantTimeEq;

use super::{
    Actor, Auth, Conn, Dialect, Error, Result, accounts::group_column, db, digest,
    password::invalid_credentials, token,
};

/// A secret-bearing value. No Debug or Serialize implementation is provided.
#[derive(Clone)]
pub struct Session {
    token: String,
    csrf: String,
    actor: Option<Actor>,
    // Present only on a freshly issued response, never restored from a cookie.
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    pub(crate) resume: Option<super::social::Kind>,
}

impl Session {
    fn new(token: String, actor: Option<Actor>) -> Self {
        // Domain separation keeps the browser-visible CSRF value distinct
        // from both the cookie and the stored selector/verifier.
        let csrf = hex::encode(digest("csrf", &token));
        Self {
            token,
            csrf,
            actor,
            #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
            resume: None,
        }
    }

    pub fn actor(&self) -> Option<&Actor> {
        self.actor.as_ref()
    }

    // The refreshed identity belongs to the request only. Never persist an
    // organization or its role in a session or browser credential.
    pub(crate) fn set_request_actor(&mut self, actor: Actor) -> Result<()> {
        if self.actor().is_none_or(|first| first.id != actor.id) {
            return Err(Error::LoginRequired);
        }
        self.actor = Some(actor);
        Ok(())
    }

    // Rate buckets and persistent form receipts are separate purposes.
    // Neither value is a session credential or a token the browser can use.
    pub(crate) fn rate_key(&self) -> [u8; 32] {
        digest("guest-rate", self.token())
    }

    pub(crate) fn submission_key(&self, message: &[u8]) -> Result<[u8; 32]> {
        use hmac::{Hmac, KeyInit, Mac};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(self.token.as_bytes())
            .map_err(|_| Error::Internal)?;
        mac.update(b"nuages/guest-submission/v1");
        mac.update(message);
        Ok(mac.finalize().into_bytes().into())
    }

    pub fn csrf(&self) -> &str {
        &self.csrf
    }

    /// For HttpOnly cookie transport exclusively.
    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn verify_csrf(&self, submitted: &str) -> Result<()> {
        if bool::from(self.csrf.as_bytes().ct_eq(submitted.as_bytes())) {
            Ok(())
        } else {
            Err(Error::Csrf)
        }
    }
}

pub fn cookie_name(secure: bool) -> &'static str {
    if secure { "__Host-nuages" } else { "nuages" }
}

/// Complete Set-Cookie field value. Only opt out of Secure for local HTTP.
pub fn cookie_value(session: Option<&Session>, secure: bool) -> String {
    let name = cookie_name(secure);
    let token = session.map_or("", Session::token);
    let clear = if session.is_none() { "; Max-Age=0" } else { "" };
    let tls = if secure { "; Secure" } else { "" };
    format!("{name}={token}; Path=/; HttpOnly; SameSite=Lax{tls}{clear}")
}

// Authenticate the entire 256-bit random value separately with a
// constant-time check, including on read paths.
fn verifier(token: &str) -> [u8; 32] {
    digest("session-verifier", token)
}

// Use the same DB clock and absolute limit when comparing the deadline and
// when renewing it. A changed configuration may shorten an existing session.
fn idle_deadline(dialect: Dialect) -> String {
    let minimum = if dialect == Dialect::Sqlite {
        "MIN"
    } else {
        "LEAST"
    };
    format!("{minimum}(expires_at, {} + ?)", dialect.now())
}

impl Auth {
    // Index the first 128 bits. Cookies minted while username login
    // was enabled cannot cross the switch to email login.
    fn selector(&self, token: &str) -> [u8; 32] {
        #[cfg(feature = "mfa")]
        if let Some(settings) = &self.config.staff_factor {
            let mode = if self.config.email_login() {
                "email"
            } else {
                "username"
            };
            // Do not accept a pre-MFA session or one issued under a longer
            // reauthentication interval. Validate the full verifier as usual.
            return digest(
                "staff-mfa-session",
                &format!(
                    "{mode}:{}:{}:{}",
                    settings.lifetime,
                    self.config.user_table(),
                    &token[..32]
                ),
            );
        }
        let purpose = if self.config.email_login() {
            "email-session-selector"
        } else {
            "session-selector"
        };
        digest(purpose, &token[..32])
    }

    async fn resolve(&self, conn: &mut Conn, cookie: &str) -> Result<Option<(Session, bool)>> {
        if cookie.len() != 64 || !cookie.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        // One statement snapshot for expiry, account state and all grants.
        let dialect = conn.dialect();
        let group = group_column(dialect);
        let rows = db::query_as::<(
            Vec<u8>,
            Option<i64>,
            Option<String>,
            Option<bool>,
            Option<String>,
            bool,
        )>(format!(
            "SELECT s.verifier, u.id, u.username, u.staff, p.permission, s.idle_until <> {}
             FROM nuages_session s
             LEFT JOIN {} u ON u.id = s.user_id
             LEFT JOIN nuages_membership m ON m.user_id = u.id
             LEFT JOIN nuages_permission p ON p.{group} = m.{group}
             WHERE s.selector = ? AND s.idle_until > {}
               AND (s.user_id IS NULL OR u.active = 1)",
            idle_deadline(dialect),
            self.users.name(),
            dialect.now(),
        ))
        .bind(i64::from(self.config.idle))
        .bind(self.selector(cookie).as_slice())
        .fetch_all(&mut *conn)
        .await?;
        let Some((proof, id, username, staff, _, refresh)) = rows.first() else {
            return Ok(None);
        };
        if !bool::from(proof.as_slice().ct_eq(&verifier(cookie))) {
            return Ok(None);
        }
        let refresh = *refresh;
        let actor = match (id, username, staff) {
            (Some(id), Some(username), Some(staff)) => Some(
                self.actor(
                    conn,
                    *id,
                    username.clone(),
                    *staff,
                    rows.into_iter().filter_map(|row| row.4).collect(),
                )
                .await?,
            ),
            (None, None, None) => None,
            _ => return Err(Error::Storage),
        };
        Ok(Some((Session::new(cookie.to_owned(), actor), refresh)))
    }

    /// A missing, expired or revoked cookie never supplies an identity or a
    /// reusable CSRF secret. Issue a new anonymous session in that case.
    pub async fn session(&self, cookie: Option<&str>) -> Result<Session> {
        if let Some(cookie) = cookie
            && let Some(session) = self.existing_session(cookie).await?
        {
            return Ok(session);
        }
        let mut conn = self.pool.acquire().await?;
        self.issue(&mut conn, None).await
    }

    /// Resume a valid browser session without issuing a new cookie or
    /// inserting an anonymous row for invalid, expired or revoked credentials.
    pub async fn existing_session(&self, token: &str) -> Result<Option<Session>> {
        let mut conn = self.pool.acquire().await?;
        let Some((session, refresh)) = self.resolve(&mut conn, token).await? else {
            return Ok(None);
        };
        // A repeated request in the same second or at the absolute cap
        // needs no writer. The snapshot has already verified this cookie.
        if !refresh {
            return Ok(Some(session));
        }
        let dialect = conn.dialect();
        let refreshed = db::query(format!(
            "UPDATE nuages_session SET idle_until = {}
             WHERE selector = ? AND verifier = ? AND idle_until > {}",
            idle_deadline(dialect),
            dialect.now(),
        ))
        .bind(i64::from(self.config.idle))
        .bind(self.selector(token).as_slice())
        .bind(verifier(token).as_slice())
        .execute(&mut conn)
        .await?;
        if refreshed.rows_affected() == 1 {
            return Ok(Some(session));
        }
        // MySQL may report zero changed rows for a same-second refresh.
        // The recheck also distinguishes concurrent logout or revocation.
        if dialect == Dialect::MySql {
            return Ok(self
                .resolve(&mut conn, token)
                .await?
                .map(|(session, _)| session));
        }
        Ok(None)
    }

    async fn issue(&self, conn: &mut Conn, actor: Option<Actor>) -> Result<Session> {
        let value = token()?;
        let absolute = self.config.absolute;
        #[cfg(feature = "mfa")]
        let absolute = match &self.config.staff_factor {
            Some(mfa) if actor.as_ref().is_some_and(Actor::is_staff) => absolute.min(mfa.lifetime),
            _ => absolute,
        };
        // idle_until is always bounded by the absolute expiry.
        let now = conn.dialect().now();
        db::query(format!(
            "DELETE FROM nuages_session WHERE idle_until <= {now}"
        ))
        .execute(&mut *conn)
        .await?;
        db::query(format!(
            "INSERT INTO nuages_session (selector, verifier, user_id, idle_until, expires_at)
             VALUES (?, ?, ?, {now} + ?, {now} + ?)"
        ))
        .bind(self.selector(&value).as_slice())
        .bind(verifier(&value).as_slice())
        .bind(actor.as_ref().map(|a| a.id))
        .bind(i64::from(self.config.idle.min(absolute)))
        .bind(i64::from(absolute))
        .execute(&mut *conn)
        .await?;
        Ok(Session::new(value, actor))
    }

    /// A guest form accepts either kind of browser session. Recheck expiry
    /// and rotation after locking, including for a request that began before
    /// a concurrent login replaced its anonymous session.
    pub(crate) async fn form_session_on(&self, conn: &mut Conn, session: &Session) -> Result<()> {
        if session.actor().is_some() {
            return match self.actor_on(conn, session).await {
                Ok(_) => Ok(()),
                Err(Error::LoginRequired) => Err(Error::Csrf),
                Err(error) => Err(error),
            };
        }
        if conn.dialect() != Dialect::Sqlite {
            db::query_scalar::<i64>(
                "SELECT idle_until FROM nuages_session WHERE selector = ? AND user_id IS NULL FOR UPDATE",
            )
            .bind(self.selector(session.token()).as_slice())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(Error::Csrf)?;
        }
        match self.resolve(conn, session.token()).await? {
            Some((current, _)) if current.actor().is_none() => Ok(()),
            _ => Err(Error::Csrf),
        }
    }

    /// Re-authorize inside the caller's write transaction. Do not trust the
    /// earlier request snapshot after parsing or waiting for the write lock.
    pub(crate) async fn actor_on(&self, conn: &mut Conn, session: &Session) -> Result<Actor> {
        let id = session.actor().ok_or(Error::LoginRequired)?.id;
        if conn.dialect() != Dialect::Sqlite {
            // Lock the user and session separately, before the outer-join
            // snapshot. A concurrent revoke/logout cannot pass this boundary.
            self.lock_active(conn, id)
                .await?
                .ok_or(Error::LoginRequired)?;
            db::query_scalar::<i64>(
                "SELECT user_id FROM nuages_session WHERE user_id = ? AND selector = ? FOR UPDATE",
            )
            .bind(id)
            .bind(self.selector(session.token()).as_slice())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(Error::LoginRequired)?;
        }
        self.reader_on(conn, session).await
    }

    /// Recheck this session and its grants in the caller's read transaction.
    /// Writers must use actor_on to acquire the user and session locks first.
    pub(crate) async fn reader_on(&self, conn: &mut Conn, session: &Session) -> Result<Actor> {
        let id = session.actor().ok_or(Error::LoginRequired)?.id;
        self.resolve(conn, session.token())
            .await?
            .and_then(|(s, _)| s.actor)
            .filter(|a| a.id == id)
            .ok_or(Error::LoginRequired)
    }

    pub async fn login(
        &self,
        session: &Session,
        identifier: &str,
        password: &str,
    ) -> Result<Session> {
        self.login_with_factor(session, identifier, password, "")
            .await
    }

    /// Sign in locally, optionally supplying the staff authenticator or
    /// one-time recovery code. Local factors remain protected even if
    /// password throttling is delegated to an external service.
    pub async fn login_with_factor(
        &self,
        session: &Session,
        identifier: &str,
        password: &str,
        factor: &str,
    ) -> Result<Session> {
        let name = self.login_name(identifier);
        let failures = self.login_failure_budget(&name);
        let row = {
            let mut conn = self.pool.acquire().await?;
            if let Some(budget) = failures {
                budget.check(&mut conn, false).await?;
            }
            let id = self.login_id(&mut conn, &name, false).await?;
            db::query_as::<(i64, i64, bool, String)>(self.users.sql(
                "SELECT id, auth_version, active, password_hash FROM nuages_user WHERE id = ?",
            ))
            .bind(id)
            .fetch_optional(&mut conn)
            .await?
        };
        let (id, version, active, hash) = row
            .map(|(id, version, active, hash)| (id, version, active, Some(hash)))
            .unwrap_or_default();
        let invalid = || {
            if self.config.email_login() {
                Error::field("email", "invalid_email_credentials")
            } else {
                invalid_credentials()
            }
        };
        let replacement = match self.passwords.verify(password, hash.clone(), true).await {
            Ok(replacement) if active => replacement,
            Ok(_) | Err(Error::Validation(_)) => {
                if let Some(budget) = failures {
                    budget.record(&self.pool).await?;
                }
                return Err(invalid());
            }
            Err(err) => return Err(err),
        };

        let mut tx = self.pool.begin_write().await?;
        // Validate the actual hash as well as the account generation. Rehashes
        // keep existing sessions and therefore do not bump auth_version.
        if !self
            .lock_login_credential(&mut tx, id, version, hash.as_deref().ok_or_else(invalid)?)
            .await?
            || (self.config.email_login()
                && self.login_id(&mut tx, &name, false).await? != Some(id))
        {
            return Err(invalid());
        }
        let user = self.actor_by_id(&mut tx, id).await?;
        let failures = failures.or_else(|| self.staff_factor_budget(&user));
        if let Some(budget) = failures {
            budget.check(&mut tx, true).await?;
        }
        let factor = self.password_factor(&mut tx, &user, factor).await;
        let recovered = match (factor, failures) {
            (Err(err @ Error::Validation(_)), Some(budget)) => {
                // Rejected factors do not mutate the device. Settle the
                // failure under the same account lock before another
                // request can test a code. No session has been consumed.
                budget.record_on(&mut tx).await?;
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                return Err(err);
            }
            (result, _) => result?,
        };
        self.consume_session(&mut tx, session).await?;
        let event = if recovered {
            self.invalidate(&mut tx, user.id).await?;
            Some(
                super::accounts::audit(
                    &mut tx,
                    Some(user.id),
                    None,
                    None,
                    "staff.factor_recovered",
                )
                .await?,
            )
        } else {
            None
        };
        if let Some(hash) = replacement {
            let written = db::query(
                self.users
                    .sql("UPDATE nuages_user SET password_hash = ? WHERE id = ?"),
            )
            .bind(hash)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            if written.rows_affected() != 1 {
                return Err(Error::Storage);
            }
        }
        let session = self.issue_login(&mut tx, session, user).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        if let Some(event) = event {
            event.committed();
        }
        Ok(session)
    }

    pub(super) async fn lock_login_credential(
        &self,
        conn: &mut Conn,
        id: i64,
        version: i64,
        expected: &str,
    ) -> Result<bool> {
        let current = db::query_scalar::<String>(format!(
            "SELECT password_hash FROM {} WHERE id = ? AND active = 1 AND auth_version = ?{}",
            self.users.name(),
            conn.dialect().for_update()
        ))
        .bind(id)
        .bind(version)
        .fetch_optional(conn)
        .await?;
        Ok(current.is_some_and(|h| bool::from(expected.as_bytes().ct_eq(h.as_bytes()))))
    }

    async fn password_factor(&self, conn: &mut Conn, user: &Actor, factor: &str) -> Result<bool> {
        #[cfg(feature = "mfa")]
        if self.config.staff_mfa_enabled() && user.is_staff() {
            return self.verify_staff(conn, user.id, factor).await;
        }
        #[cfg(not(feature = "mfa"))]
        let _ = (conn, user);
        if !factor.is_empty() {
            return Err(Error::field("factor", "invalid_factor"));
        }
        Ok(false)
    }

    /// The caller has locked the account and verified its generation and
    /// admission policy. Consume the previous browser credential exactly once.
    #[cfg(any(
        all(test, feature = "sqlite"),
        feature = "github",
        feature = "google",
        feature = "microsoft"
    ))]
    pub(super) async fn rotate_session(
        &self,
        conn: &mut Conn,
        session: &Session,
        user: Actor,
    ) -> Result<Session> {
        // Login methods without a local second factor cannot mint privileged sessions.
        if user.is_staff() && self.config.staff_mfa_enabled() {
            return Err(Error::Forbidden);
        }
        self.consume_session(conn, session).await?;
        self.issue_login(conn, session, user).await
    }

    async fn issue_login(
        &self,
        conn: &mut Conn,
        _previous: &Session,
        user: Actor,
    ) -> Result<Session> {
        let next = self.issue(conn, Some(user)).await?;
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        let next = self.resume_connections(conn, _previous, next).await?;
        Ok(next)
    }

    async fn consume_session(&self, conn: &mut Conn, session: &Session) -> Result<()> {
        let consumed = db::query(format!(
            "DELETE FROM nuages_session WHERE selector = ? AND verifier = ? AND idle_until > {}",
            conn.dialect().now(),
        ))
        .bind(self.selector(session.token()).as_slice())
        .bind(verifier(session.token()).as_slice())
        .execute(&mut *conn)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(Error::Csrf);
        }
        Ok(())
    }

    /// Do the expensive verification before taking any write lock. The
    /// caller must still use actor_on to recheck this session before writing.
    pub(super) async fn verify_current_password(&self, id: i64, password: &str) -> Result<()> {
        self.attempt("change-owner", &id.to_string()).await?;
        let hash = db::query_scalar::<String>(
            self.users
                .sql("SELECT password_hash FROM nuages_user WHERE id = ? AND active = 1"),
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        self.passwords
            .verify(password, hash, false)
            .await
            .map_err(|e| match e {
                Error::Validation(_) => Error::field("password", "invalid_current_password"),
                other => other,
            })?;
        Ok(())
    }

    /// Revoke only the current device. Repeated logout is idempotent.
    pub async fn logout(&self, session: &Session) -> Result<()> {
        db::query("DELETE FROM nuages_session WHERE selector = ? AND verifier = ?")
            .bind(self.selector(session.token()).as_slice())
            .bind(verifier(session.token()).as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
