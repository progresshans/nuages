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
}

impl Session {
    fn new(token: String, actor: Option<Actor>) -> Self {
        // Domain separation keeps the browser-visible CSRF value distinct
        // from both the cookie and the stored selector/verifier.
        let csrf = hex::encode(digest("csrf", &token));
        Self { token, csrf, actor }
    }

    pub fn actor(&self) -> Option<&Actor> {
        self.actor.as_ref()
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

// Index using the first 128 random bits. Authenticate the *entire* 256-bit
// random value separately with a constant-time check, including on read paths.
fn selector(token: &str) -> [u8; 32] {
    digest("session-selector", &token[..32])
}

fn verifier(token: &str) -> [u8; 32] {
    digest("session-verifier", token)
}

impl Auth {
    async fn resolve(&self, conn: &mut Conn, cookie: &str) -> Result<Option<Session>> {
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
        )>(format!(
            "SELECT s.verifier, u.id, u.username, u.staff, p.permission
             FROM nuages_session s
             LEFT JOIN {} u ON u.id = s.user_id
             LEFT JOIN nuages_membership m ON m.user_id = u.id
             LEFT JOIN nuages_permission p ON p.{group} = m.{group}
             WHERE s.selector = ? AND s.idle_until > {}
               AND (s.user_id IS NULL OR u.active = 1)",
            self.users.name(),
            dialect.now(),
        ))
        .bind(selector(cookie).as_slice())
        .fetch_all(&mut *conn)
        .await?;
        let Some((proof, id, username, staff, _)) = rows.first() else {
            return Ok(None);
        };
        if !bool::from(proof.as_slice().ct_eq(&verifier(cookie))) {
            return Ok(None);
        }
        let actor = match (id, username, staff) {
            (Some(id), Some(username), Some(staff)) => Some(self.actor(
                *id,
                username.clone(),
                *staff,
                rows.into_iter().filter_map(|row| row.4).collect(),
            )?),
            (None, None, None) => None,
            _ => return Err(Error::Storage),
        };
        Ok(Some(Session::new(cookie.to_owned(), actor)))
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
        let Some(session) = self.resolve(&mut conn, token).await? else {
            return Ok(None);
        };
        let dialect = conn.dialect();
        let minimum = if dialect == Dialect::Sqlite {
            "MIN"
        } else {
            "LEAST"
        };
        let now = dialect.now();
        let refreshed = db::query(format!(
            "UPDATE nuages_session SET idle_until = {minimum}(expires_at, {now} + ?)
             WHERE selector = ? AND idle_until > {now}"
        ))
        .bind(i64::from(self.config.idle))
        .bind(selector(token).as_slice())
        .execute(&mut conn)
        .await?;
        if refreshed.rows_affected() == 1 {
            return Ok(Some(session));
        }
        // MySQL may report zero changed rows for a same-second refresh.
        // The recheck also distinguishes concurrent logout or revocation.
        if dialect == Dialect::MySql {
            return self.resolve(&mut conn, token).await;
        }
        Ok(None)
    }

    async fn issue(&self, conn: &mut Conn, actor: Option<Actor>) -> Result<Session> {
        let value = token()?;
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
        .bind(selector(&value).as_slice())
        .bind(verifier(&value).as_slice())
        .bind(actor.as_ref().map(|a| a.id))
        .bind(i64::from(self.config.idle))
        .bind(i64::from(self.config.absolute))
        .execute(&mut *conn)
        .await?;
        Ok(Session::new(value, actor))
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
            .bind(selector(session.token()).as_slice())
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(Error::LoginRequired)?;
        }
        self.resolve(conn, session.token())
            .await?
            .and_then(|s| s.actor)
            .filter(|a| a.id == id)
            .ok_or(Error::LoginRequired)
    }

    pub async fn login(
        &self,
        session: &Session,
        username: &str,
        password: &str,
    ) -> Result<Session> {
        let name = (self.config.identifier)(username);
        self.attempt("login", &name).await?;
        let row = {
            let mut conn = self.pool.acquire().await?;
            let id = self.lookup_id(&mut conn, &name, false).await?;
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
        let replacement = self.passwords.verify(password, hash).await?;
        if !active {
            return Err(invalid_credentials());
        }

        let mut tx = self.pool.begin_write().await?;
        // A reset, suspension or privilege change during hashing invalidates
        // this authentication attempt. Do not promote a stale browser session.
        if self.lock_active(&mut tx, id).await? != Some(version) {
            return Err(invalid_credentials());
        }
        let consumed = db::query(format!(
            "DELETE FROM nuages_session WHERE selector = ? AND verifier = ? AND idle_until > {}",
            tx.dialect().now(),
        ))
        .bind(selector(session.token()).as_slice())
        .bind(verifier(session.token()).as_slice())
        .execute(&mut *tx)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(Error::Csrf);
        }
        if let Some(hash) = replacement {
            db::query(
                self.users
                    .sql("UPDATE nuages_user SET password_hash = ? WHERE id = ?"),
            )
            .bind(hash)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        let user = self.actor_by_id(&mut tx, id).await?;
        let session = self.issue(&mut tx, Some(user)).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(session)
    }

    /// Revoke only the current device. Repeated logout is idempotent.
    pub async fn logout(&self, session: &Session) -> Result<()> {
        db::query("DELETE FROM nuages_session WHERE selector = ? AND verifier = ?")
            .bind(selector(session.token()).as_slice())
            .bind(verifier(session.token()).as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
