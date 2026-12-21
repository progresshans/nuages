//! Shared browser intent, explicit identity linking, session issuance and
//! revocation. Only provider code translates an external proof to a subject.
mod config;
pub(in crate::auth) mod transport;
use super::{Accounts, Auth, Conn, Error, Result, Session, accounts, db, digest, token};
pub(crate) use config::Kind;
pub(in crate::auth) use config::{Provider, Settings};
use serde::Serialize;

pub(in crate::auth) struct Authorization {
    pub(in crate::auth) url: String,
    pub(in crate::auth) state: String,
    pub(in crate::auth) verifier: String,
}

pub(in crate::auth) struct Profile {
    pub(in crate::auth) subject: Subject,
    pub(in crate::auth) login: String,
}

pub(in crate::auth) enum Subject {
    Github(i64),
}

impl Provider {
    fn authorize(&self, callback: &str) -> Result<Authorization> {
        match self.kind {
            Kind::Github => self.github_authorize(callback),
        }
    }
    async fn exchange(
        &self,
        callback: &str,
        code: String,
        verifier: String,
        issuer: Option<String>,
    ) -> Result<Profile> {
        match self.kind {
            Kind::Github => self.github_exchange(callback, code, verifier, issuer).await,
        }
    }
}

#[derive(Copy, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Login,
    Link,
}

impl Action {
    fn owner(self, session: &Session, kind: Kind) -> Result<Option<i64>> {
        match (self, session.actor()) {
            (Self::Login, None) => Ok(None),
            (Self::Login, Some(_)) => Err(kind.denied()),
            (Self::Link, Some(actor)) => Ok(Some(actor.id)),
            (Self::Link, None) => Err(Error::LoginRequired),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Pending {
    action: Action,
    login: String,
    ticket: String,
}

pub(crate) struct Flow<'a> {
    auth: &'a Auth,
    provider: &'a Provider,
    session: &'a Session,
    callback: String,
    site: [u8; 32],
    key: [u8; 32],
}

impl Auth {
    pub(crate) fn social<'a>(
        &'a self,
        kind: Kind,
        origin: &str,
        session: &'a Session,
    ) -> Result<Flow<'a>> {
        let provider = self.config.provider(kind).ok_or(Error::NotFound)?;
        let site = serde_json::to_string(&(
            origin,
            &provider.client_id,
            self.config.principal_table(),
            self.config.email_login(),
        ))?;
        Ok(Flow {
            auth: self,
            provider,
            session,
            callback: format!("{origin}{}", kind.callback()),
            site: digest(kind.names().site, &site),
            key: digest(kind.names().session, session.token()),
        })
    }
}

impl Flow<'_> {
    pub(crate) async fn linked(&self) -> Result<bool> {
        let owner = self.session.actor().ok_or(Error::LoginRequired)?;
        Ok(db::query_scalar::<i64>(
            "SELECT user_id FROM nuages_github_identity WHERE site_key = ? AND user_id = ?",
        )
        .bind(self.site.as_slice())
        .bind(owner.id)
        .fetch_optional(&self.auth.pool)
        .await?
        .is_some())
    }

    pub(crate) async fn begin(&self, action: Action) -> Result<String> {
        let owner = action.owner(self.session, self.provider.kind)?;
        self.auth
            .attempt(self.provider.kind.names().start, &hex::encode(self.key))
            .await?;
        let request = self.provider.authorize(&self.callback)?;
        let mut tx = self.auth.pool.begin_write().await?;
        let now = tx.dialect().now();
        if owner.is_some() {
            self.auth.actor_on(&mut tx, self.session).await?;
        }
        // One live intent per session. A second start also supersedes any
        // confirmation already displayed in another tab.
        db::query(format!(
            "DELETE FROM nuages_github_flow WHERE expires_at <= {now} OR session_key = ?"
        ))
        .bind(self.key.as_slice())
        .execute(&mut *tx)
        .await?;
        db::query(format!(
            "INSERT INTO nuages_github_flow (session_key, site_key, state_hash, verifier, owner_id, expires_at)
             VALUES (?, ?, ?, ?, ?, {now} + 300)"
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(digest(self.provider.kind.names().state, &request.state).as_slice())
        .bind(&request.verifier)
        .bind(owner)
        .execute(&mut *tx).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(request.url)
    }

    /// Claim even a denied authorization once. No open transaction or pooled
    /// connection crosses either network request.
    async fn claim(&self, state: &[u8; 32]) -> Result<(String, Option<i64>)> {
        let mut tx = self.auth.pool.begin_write().await?;
        let dialect = tx.dialect();
        let proof = db::query_as::<(String, Option<i64>)>(format!(
            "SELECT verifier, owner_id FROM nuages_github_flow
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
        db::query("UPDATE nuages_github_flow SET verifier = NULL WHERE session_key = ?")
            .bind(self.key.as_slice())
            .execute(&mut *tx)
            .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(proof)
    }

    async fn subject(&self, conn: &mut Conn, subject: i64) -> Result<i64> {
        db::query_scalar::<i64>(
            "SELECT user_id FROM nuages_github_identity WHERE site_key = ? AND subject_id = ?",
        )
        .bind(self.site.as_slice())
        .bind(subject)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| self.provider.kind.denied())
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
            .exchange(&self.callback, code, verifier, issuer)
            .await?;
        let mut tx = self.auth.pool.begin_write().await?;
        let Subject::Github(subject) = profile.subject;
        let id = match owner {
            Some(_) => self.auth.actor_on(&mut tx, self.session).await?.id,
            None => self.subject(&mut tx, subject).await?,
        };
        let version = self
            .auth
            .lock_active(&mut tx, id)
            .await?
            .ok_or_else(|| self.provider.kind.denied())?;
        let saved = db::query(format!(
            "UPDATE nuages_github_flow
             SET subject_id = ?, handle = ?, target_id = ?, auth_version = ?, ticket = ?
             WHERE session_key = ? AND site_key = ? AND state_hash = ?
             AND verifier IS NULL AND ticket IS NULL AND expires_at > {}",
            tx.dialect().now()
        ))
        .bind(subject)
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
        let (owner, login, ticket) = db::query_as::<(Option<i64>, String, String)>(format!(
            "SELECT owner_id, handle, ticket FROM nuages_github_flow
             WHERE session_key = ? AND site_key = ? AND ticket IS NOT NULL AND expires_at > {}",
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
        Ok(Pending {
            action: if owner.is_some() {
                Action::Link
            } else {
                Action::Login
            },
            login,
            ticket,
        })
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
        match (owner, password) {
            (Some(id), Some(password)) => self.auth.verify_current_password(id, password).await?,
            (None, None) => {}
            _ => return Err(Error::Invalid("social confirmation fields")),
        }
        let mut tx = self.auth.pool.begin_write().await?;
        let now = tx.dialect().now();
        let (expected, subject, id, version) =
            db::query_as::<(Option<i64>, i64, i64, i64)>(format!(
                "SELECT owner_id, subject_id, target_id, auth_version FROM nuages_github_flow
             WHERE session_key = ? AND site_key = ? AND ticket = ? AND expires_at > {now}"
            ))
            .bind(self.key.as_slice())
            .bind(self.site.as_slice())
            .bind(ticket)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| self.provider.kind.denied())?;
        // Lock the principal before any session or proof rows. Recheck that
        // the exact confirmation survived waiting for this lock.
        if expected != owner
            || owner.is_some_and(|uid| uid != id)
            || self.auth.lock_active(&mut tx, id).await? != Some(version)
        {
            return Err(self.provider.kind.denied());
        }
        let consumed = db::query(format!(
            "DELETE FROM nuages_github_flow
             WHERE session_key = ? AND site_key = ? AND ticket = ? AND expires_at > {now}"
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(ticket)
        .execute(&mut *tx)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(self.provider.kind.denied());
        }
        let (session, operation) = match action {
            Action::Login => {
                if self.subject(&mut tx, subject).await? != id {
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
            Action::Link => {
                self.auth.actor_on(&mut tx, self.session).await?;
                let inserted = db::query(
                    "INSERT INTO nuages_github_identity (site_key, subject_id, user_id) VALUES (?, ?, ?)"
                )
                .bind(self.site.as_slice()).bind(subject).bind(id)
                .execute(&mut *tx).await;
                if let Err(e) = inserted {
                    return Err(match Error::from(e) {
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

    pub(crate) async fn unlink(&self, password: &str) -> Result<()> {
        let id = self.session.actor().ok_or(Error::LoginRequired)?.id;
        self.auth.verify_current_password(id, password).await?;
        let mut tx = self.auth.pool.begin_write().await?;
        self.auth.actor_on(&mut tx, self.session).await?;
        let deleted =
            db::query("DELETE FROM nuages_github_identity WHERE site_key = ? AND user_id = ?")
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
