//! Shared browser intent, explicit identity linking, session issuance and
//! revocation. Only provider code translates an external proof to a subject.
mod access;
mod config;
mod connect;
mod enrollment;
pub(crate) const ACCESS_SCHEMA: &str = include_str!("access.sql");
pub(crate) const RECOVERY_SITE_SCHEMA: &str = include_str!("recovery_site.sql");
#[cfg(any(feature = "google", feature = "microsoft"))]
mod oidc;
#[cfg(all(
    test,
    feature = "sqlite",
    any(feature = "google", feature = "microsoft")
))]
mod oidc_tests;
mod storage;
use storage::Key;
#[cfg(any(feature = "google", feature = "microsoft"))]
pub(crate) const OIDC_SCHEMA: &str = include_str!("oidc.sql");
pub(in crate::auth) mod transport;
use super::{Accounts, Auth, Conn, Error, Result, Session, accounts, db, digest, token};
pub(crate) use config::Kind;
pub(in crate::auth) use config::{Provider, Settings};
use serde::Serialize;

pub(in crate::auth) struct Authorization {
    pub(in crate::auth) url: String,
    pub(in crate::auth) state: String,
    pub(in crate::auth) verifier: String,
    #[cfg(any(feature = "google", feature = "microsoft"))]
    pub(in crate::auth) nonce: Option<String>,
}

pub(in crate::auth) struct Contact {
    pub(in crate::auth) address: String,
    pub(in crate::auth) authoritative: bool,
}

pub(in crate::auth) struct Profile {
    pub(in crate::auth) contact: Option<Contact>,
    pub(in crate::auth) subject: Subject,
    pub(in crate::auth) login: String,
}

pub(in crate::auth) enum Subject {
    #[cfg(feature = "github")]
    Github(i64),
    #[cfg(any(feature = "google", feature = "microsoft"))]
    Oidc { issuer: String, sub: String },
}

impl Provider {
    fn authorize(&self, callback: &str, _ask_email: bool) -> Result<Authorization> {
        match self.kind {
            #[cfg(feature = "github")]
            Kind::Github => self.github_authorize(callback, _ask_email),
            #[cfg(any(feature = "google", feature = "microsoft"))]
            _ => oidc::authorize(self, callback),
        }
    }
    async fn exchange(
        &self,
        callback: &str,
        code: String,
        verifier: String,
        issuer: Option<String>,
        #[cfg(feature = "github")] needs_contact: impl AsyncFnOnce(i64) -> Result<bool>,
    ) -> Result<Profile> {
        match self.kind {
            #[cfg(feature = "github")]
            Kind::Github => {
                self.github_exchange(callback, code, verifier, issuer, needs_contact)
                    .await
            }
            #[cfg(any(feature = "google", feature = "microsoft"))]
            _ => {
                let (verifier, nonce): (String, String) =
                    serde_json::from_str(&verifier).map_err(|_| Error::Storage)?;
                oidc::exchange(self, callback, code, verifier, nonce, issuer).await
            }
        }
    }
}

#[derive(Copy, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Login,
    Link,
    Reauth,
    Signup,
    Email,
    Connect,
}

impl Action {
    fn purpose(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Link => "link",
            Self::Reauth => "reauth",
            Self::Signup => "signup",
            Self::Email => "email",
            Self::Connect => "connect",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self> {
        match value {
            "login" => Ok(Self::Login),
            "link" => Ok(Self::Link),
            "reauth" => Ok(Self::Reauth),
            "signup" => Ok(Self::Signup),
            "email" => Ok(Self::Email),
            "connect" => Ok(Self::Connect),
            _ => Err(Error::field("action", "invalid_input")),
        }
    }

    fn owner(self, session: &Session, kind: Kind) -> Result<Option<i64>> {
        match (self, session.actor()) {
            (Self::Login, None) => Ok(None),
            (Self::Login, Some(_)) => Err(kind.denied()),
            (Self::Email | Self::Signup, _) => Err(kind.denied()),
            (Self::Link | Self::Reauth | Self::Connect, Some(actor)) => Ok(Some(actor.id)),
            (Self::Link | Self::Reauth | Self::Connect, None) => Err(Error::LoginRequired),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Pending {
    pub(crate) action: Action,
    login: String,
    pub(crate) ticket: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
}

pub(crate) struct Flow<'a> {
    auth: &'a Auth,
    provider: &'a Provider,
    session: &'a Session,
    origin: &'a str,
    callback: String,
    site: [u8; 32],
    key: [u8; 32],
}

impl Auth {
    pub(crate) fn social<'a>(
        &'a self,
        kind: Kind,
        origin: &'a str,
        session: &'a Session,
    ) -> Result<Flow<'a>> {
        let provider = self.config.provider(kind).ok_or(Error::NotFound)?;
        let site = serde_json::to_string(&(
            origin,
            &provider.client_id,
            self.config.principal_table(),
            self.config.email_login(),
        ))?;
        // Keep the existing GitHub and Google namespaces byte-for-byte.
        // A change of Microsoft directory invalidates any earlier approval.
        #[cfg(feature = "microsoft")]
        let site = if kind == Kind::Microsoft {
            serde_json::to_string(&(site, &provider.tenant))?
        } else {
            site
        };
        Ok(Flow {
            auth: self,
            provider,
            session,
            origin,
            callback: format!("{origin}{}", kind.callback()),
            site: digest(kind.names().site, &site),
            key: digest(kind.names().session, session.token()),
        })
    }
}

impl Flow<'_> {
    pub(crate) async fn begin(&self, action: Action) -> Result<String> {
        if !matches!(action, Action::Login | Action::Link | Action::Reauth) {
            return Err(self.provider.kind.denied());
        }
        let owner = action.owner(self.session, self.provider.kind)?;
        self.auth
            .attempt(self.provider.kind.names().start, &hex::encode(self.key))
            .await?;
        let request = self
            .provider
            .authorize(&self.callback, self.ask_email(owner))?;
        // Consume the nonce and PKCE verifier in the same atomic claim.
        // GitHub's existing raw verifier format stays valid on upgrades.
        let verifier = match self.provider.kind {
            #[cfg(feature = "github")]
            Kind::Github => request.verifier,
            #[cfg(any(feature = "google", feature = "microsoft"))]
            _ => serde_json::to_string(&(request.verifier, request.nonce.ok_or(Error::Internal)?))?,
        };
        let mut tx = self.auth.pool.begin_write().await?;
        let now = tx.dialect().now();
        if let Some(id) = owner {
            self.auth.actor_on(&mut tx, self.session).await?;
            if matches!(action, Action::Reauth) && !self.linked_on(&mut tx, id).await? {
                return Err(self.provider.kind.denied());
            }
        }
        let flows = self.provider.kind.storage().flow();
        let state = digest(self.provider.kind.names().state, &request.state);
        db::query(format!(
            "DELETE FROM nuages_social_intent WHERE expires_at <= {now}
               OR state_hash IN (SELECT state_hash FROM {flows} WHERE session_key = ?)"
        ))
        .bind(self.key.as_slice())
        .execute(&mut *tx)
        .await?;
        // One live intent per provider and session. A second start also supersedes any
        // confirmation already displayed in another tab.
        db::query(format!(
            "DELETE FROM {flows} WHERE expires_at <= {now} OR session_key = ?"
        ))
        .bind(self.key.as_slice())
        .execute(&mut *tx)
        .await?;
        db::query(format!(
            "INSERT INTO {flows} (session_key, site_key, state_hash, verifier, owner_id, expires_at)
             VALUES (?, ?, ?, ?, ?, {now} + 300)"
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(state.as_slice())
        .bind(verifier)
        .bind(owner)
        .execute(&mut *tx)
        .await?;
        db::query(format!(
            "INSERT INTO nuages_social_intent (state_hash,purpose,expires_at)
              SELECT state_hash,?,expires_at FROM {flows} WHERE state_hash = ?"
        ))
        .bind(action.purpose())
        .bind(state.as_slice())
        .execute(&mut *tx)
        .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(request.url)
    }

    /// Claim even a denied authorization once. No open transaction or pooled
    /// connection crosses either network request.
    async fn claim(&self, state: &[u8; 32]) -> Result<(String, Option<i64>)> {
        let mut tx = self.auth.pool.begin_write().await?;
        let dialect = tx.dialect();
        let flows = self.provider.kind.storage().flow();
        let proof = db::query_as::<(String, Option<i64>)>(format!(
            "SELECT verifier, owner_id FROM {flows}
             WHERE session_key = ? AND site_key = ? AND state_hash = ?
             AND verifier IS NOT NULL AND expires_at > {}{}",
            dialect.now(),
            dialect.for_update()
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(state.as_slice())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| self.provider.kind.denied())?;
        db::query(format!(
            "UPDATE {flows} SET verifier = NULL WHERE session_key = ?"
        ))
        .bind(self.key.as_slice())
        .execute(&mut *tx)
        .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(proof)
    }

    fn ask_email(&self, owner: Option<i64>) -> bool {
        owner.is_none() && self.auth.config.email_login() && self.auth.config.allows_social_signup()
    }

    async fn subject(&self, conn: &mut Conn, subject: Key) -> Result<Option<i64>> {
        let table = self.provider.kind.storage().identity();
        let query = db::query(format!(
            "SELECT user_id FROM {table} WHERE site_key = ? AND subject_id = ?"
        ))
        .bind(self.site.as_slice());
        Ok(subject
            .bind(query)
            .scalar::<i64>()
            .fetch_optional(conn)
            .await?)
    }

    /// Only create a pending proof here. A GET can never link an identity
    /// or issue a signed-in cookie, even with a genuine authorization code.
    pub(crate) async fn callback(
        &self,
        state: String,
        code: Option<String>,
        issuer: Option<String>,
    ) -> Result<()> {
        let state = digest(self.provider.kind.names().state, &state);
        let (verifier, owner) = self.claim(&state).await?;
        let code = code
            .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or_else(|| self.provider.kind.denied())?;
        if owner != self.session.actor().map(|a| a.id) {
            return Err(self.provider.kind.denied());
        }
        let profile = self
            .provider
            .exchange(
                &self.callback,
                code,
                verifier,
                issuer,
                #[cfg(feature = "github")]
                async |id| {
                    if !self.ask_email(owner) {
                        return Ok(false);
                    }
                    // This connection is returned before GitHub can be queried again.
                    let mut conn = self.auth.pool.acquire().await?;
                    Ok(self.subject(&mut conn, Key::Number(id)).await?.is_none())
                },
            )
            .await?;
        // The optional contact lookup cannot establish ownership. Resolve
        // the current link again under the ordinary callback transaction.
        let mut tx = self.auth.pool.begin_write().await?;
        let subject = profile.subject.key()?;
        let flows = self.provider.kind.storage().flow();
        let known = match owner {
            Some(_) => Some(self.auth.actor_on(&mut tx, self.session).await?.id),
            None => self.subject(&mut tx, subject).await?,
        };
        let (id, version) = match known {
            Some(id) => self.target(&mut tx, id).await?,
            None => self.enrollment(&mut tx, &state, profile.contact).await?,
        };
        let save = db::query(format!(
            "UPDATE {flows}
             SET subject_id = ?, handle = ?, target_id = ?, auth_version = ?, ticket = ?
             WHERE session_key = ? AND site_key = ? AND state_hash = ?
             AND verifier IS NULL AND ticket IS NULL AND expires_at > {}",
            tx.dialect().now()
        ));
        let saved = subject
            .bind(save)
            .bind(profile.login)
            .bind(id)
            .bind(version)
            .bind(token()?)
            .bind(self.key.as_slice())
            .bind(self.site.as_slice())
            .bind(state.as_slice())
            .execute(&mut *tx)
            .await?;
        if saved.rows_affected() != 1 {
            return Err(self.provider.kind.denied());
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }

    pub(crate) async fn pending(&self) -> Result<Pending> {
        let flows = self.provider.kind.storage().flow();
        let (owner, login, ticket, purpose, email) =
            db::query_as::<(Option<i64>, String, String, String, Option<String>)>(format!(
                "SELECT owner_id, handle, ticket, purpose, address FROM {flows} f
             JOIN nuages_social_intent i ON f.state_hash = i.state_hash
             WHERE session_key = ? AND site_key = ? AND ticket IS NOT NULL AND f.expires_at > {}",
                self.auth.pool.dialect().now()
            ))
            .bind(self.key.as_slice())
            .bind(self.site.as_slice())
            .fetch_optional(&self.auth.pool)
            .await?
            .ok_or_else(|| self.provider.kind.denied())?;
        if owner != self.session.actor().map(|a| a.id) {
            return Err(self.provider.kind.denied());
        }
        let action = Action::parse(&purpose)?;
        if matches!(action, Action::Signup | Action::Email | Action::Connect)
            && !self.auth.config.allows_social_signup()
        {
            return Err(self.provider.kind.denied());
        }
        Ok(Pending {
            action,
            username: matches!(action, Action::Signup).then(|| enrollment::suggestion(&ticket)),
            email: if matches!(action, Action::Connect) {
                None
            } else {
                email
            },
            login,
            ticket,
        })
    }

    async fn consume(&self, conn: &mut Conn, row: &db::Row, ticket: &str) -> Result<()> {
        let flows = self.provider.kind.storage().flow();
        let now = conn.dialect().now();
        let consumed = db::query(format!(
            "DELETE FROM {flows}
             WHERE session_key = ? AND site_key = ? AND ticket = ? AND expires_at > {now}"
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(ticket)
        .execute(&mut *conn)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(self.provider.kind.denied());
        }
        db::query("DELETE FROM nuages_social_intent WHERE state_hash = ?")
            .bind(row.try_get::<Vec<u8>>("state_hash")?)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    /// The ticket names the exact profile the user saw. A successful link
    /// forces a fresh local login and revokes older sessions on every device.
    pub(crate) async fn confirm(
        &self,
        action: Action,
        ticket: &str,
        password: Option<&str>,
    ) -> Result<Option<Session>> {
        let owner = action.owner(self.session, self.provider.kind)?;
        if ticket.len() != 64 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.provider.kind.denied());
        }
        let verified = if matches!(action, Action::Link) {
            self.access().verify(password).await?
        } else if password.is_some() {
            return Err(Error::Invalid("social confirmation fields"));
        } else {
            None
        };
        let mut tx = self.auth.pool.begin_write().await?;
        let now = tx.dialect().now();
        let store = self.provider.kind.storage();
        let flows = store.flow();
        let row = db::query(format!(
            "SELECT owner_id, subject_id, target_id, auth_version, f.state_hash, address FROM {flows} f
             JOIN nuages_social_intent i ON f.state_hash = i.state_hash
             WHERE session_key = ? AND site_key = ? AND ticket = ? AND f.expires_at > {now} AND purpose = ?"
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(ticket)
        .bind(action.purpose())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| self.provider.kind.denied())?;
        let expected: Option<i64> = row.try_get("owner_id")?;
        let subject = store.read(&row)?;
        let id: i64 = row.try_get("target_id")?;
        let version: i64 = row.try_get("auth_version")?;
        // Lock the principal before any session or proof rows. Recheck that
        // the exact confirmation survived waiting for this lock.
        if expected != owner
            || owner.is_some_and(|uid| uid != id)
            || self.auth.lock_active(&mut tx, id).await? != Some(version)
        {
            return Err(self.provider.kind.denied());
        }
        self.consume(&mut tx, &row, ticket).await?;
        let (session, operation) = match action {
            Action::Reauth => {
                self.auth.actor_on(&mut tx, self.session).await?;
                if self.subject(&mut tx, subject).await? != Some(id) {
                    return Err(self.provider.kind.denied());
                }
                self.access().mark_recent(&mut tx, id, version).await?;
                (None, "social.reauthenticated")
            }
            Action::Login => {
                if self.subject(&mut tx, subject).await? != Some(id) {
                    return Err(self.provider.kind.denied());
                }
                let actor = self.auth.actor_by_id(&mut tx, id).await?;
                if actor.is_staff() && self.auth.config.staff_mfa_enabled() {
                    return Err(Error::field("", self.provider.kind.names().mfa));
                }
                let session = self
                    .auth
                    .rotate_session(&mut tx, self.session, actor)
                    .await?;
                (Some(session), self.provider.kind.names().login)
            }
            Action::Email | Action::Signup => return Err(self.provider.kind.denied()),
            Action::Link | Action::Connect => {
                if matches!(action, Action::Connect) {
                    self.check_connection(&mut tx, id, &row).await?;
                } else {
                    self.access().authorize_on(&mut tx, verified).await?;
                }
                if let Err(err) = self.attach(&mut tx, subject, id).await {
                    return Err(match err {
                        Error::Duplicate => self.provider.kind.denied(),
                        other => other,
                    });
                }
                self.auth.invalidate(&mut tx, id).await?;
                (None, self.provider.kind.names().linked)
            }
        };
        let event = accounts::audit(&mut tx, Some(id), None, None, operation).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(session)
    }

    pub(crate) async fn unlink(&self, password: Option<&str>) -> Result<()> {
        let access = self.access();
        let verified = access.verify(password).await?;
        let mut tx = self.auth.pool.begin_write().await?;
        let id = access.authorize_on(&mut tx, verified).await?;
        access
            .check_removal(&mut tx, id, self.provider.kind)
            .await?;
        let table = self.provider.kind.storage().identity();
        let deleted = db::query(format!(
            "DELETE FROM {table} WHERE site_key = ? AND user_id = ?"
        ))
        .bind(self.site.as_slice())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if deleted.rows_affected() != 1 {
            return Err(self.provider.kind.denied());
        }
        self.auth.invalidate(&mut tx, id).await?;
        let event = accounts::audit(
            &mut tx,
            Some(id),
            None,
            None,
            self.provider.kind.names().unlinked,
        )
        .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(())
    }
}
