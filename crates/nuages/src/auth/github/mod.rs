//! A GitHub identity is a second login method for an existing local account.
//! Only the numeric subject from GET /user determines identity. A handle is
//! short-lived display data for the explicit browser confirmation.

mod provider;
#[cfg(all(test, feature = "sqlite"))]
mod tests;

use super::{Accounts, Auth, Conn, Error, Result, Session, accounts, db, digest, token};
pub(super) use provider::Provider;
use serde::Serialize;

pub(crate) const SCHEMA: &str = include_str!("schema.sql");
pub(crate) const CALLBACK: &str = "/auth/github/callback/";

impl Accounts {
    /// Enable an OAuth app registered at GitHub.com. The callback is always
    /// the configured application origin followed by /auth/github/callback/.
    #[must_use]
    pub fn github(
        mut self,
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
    ) -> Self {
        self.github = Some(Provider {
            client_id: client_id.into(),
            secret: client_secret.into(),
            #[cfg(test)]
            local: None,
        });
        self
    }

    /// Fixed local frontend page after the GitHub callback. The frontend
    /// reads the pending identity and submits the confirmation separately.
    #[must_use]
    pub fn github_return_path(mut self, path: impl Into<String>) -> Self {
        self.github_return_path = Some(path.into());
        self
    }

    pub fn github_enabled(&self) -> bool {
        self.github.is_some()
    }

    pub(crate) fn github_destination(&self) -> &str {
        self.github_return_path
            .as_deref()
            .unwrap_or(if self.headless {
                "/api/auth/github/pending/"
            } else {
                "/auth/github/confirm/"
            })
    }

    pub(super) fn validate_github(&self) -> Result<()> {
        if let Some(provider) = &self.github
            && [&provider.client_id, &provider.secret]
                .into_iter()
                .any(|s| s.is_empty() || s.len() > 256 || !s.bytes().all(|c| c.is_ascii_graphic()))
        {
            return Err(Error::Schema("invalid GitHub OAuth app credentials".into()));
        }
        if let Some(path) = &self.github_return_path
            && (!self.github_enabled()
                || !path.starts_with('/')
                || path.contains("//")
                || path == CALLBACK
                || path.len() > 1024
                || !path
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_')))
        {
            return Err(Error::Schema(
                "expected a fixed local GitHub return path".into(),
            ));
        }
        Ok(())
    }
}

pub(crate) fn denied() -> Error {
    Error::field("", "github_denied")
}

#[derive(Copy, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Login,
    Link,
}

impl Action {
    fn owner(self, session: &Session) -> Result<Option<i64>> {
        match (self, session.actor()) {
            (Self::Login, None) => Ok(None),
            (Self::Login, Some(_)) => Err(denied()),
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
    pub(crate) fn github<'a>(&'a self, origin: &str, session: &'a Session) -> Result<Flow<'a>> {
        let provider = self.config.github.as_ref().ok_or(Error::NotFound)?;
        let site = serde_json::to_string(&(
            origin,
            &provider.client_id,
            self.config.user_table(),
            self.config.email_login(),
        ))?;
        Ok(Flow {
            auth: self,
            provider,
            session,
            callback: format!("{origin}{CALLBACK}"),
            site: digest("github-site", &site),
            key: digest("github-session", session.token()),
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
        let owner = action.owner(self.session)?;
        self.auth
            .attempt("github-start", &hex::encode(self.key))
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
        .bind(digest("github-state", request.state.secret()).as_slice())
        .bind(request.verifier.secret())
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
        .ok_or_else(denied)?;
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
        .ok_or_else(denied)
    }

    /// Only create a pending proof here. A GET can never link an identity
    /// or issue a signed-in cookie, even with a genuine authorization code.
    pub(crate) async fn callback(&self, state: &str, code: Option<&str>) -> Result<()> {
        let state = digest("github-state", state);
        let (verifier, owner) = self.claim(&state).await?;
        let code = code
            .filter(|c| !c.is_empty() && c.len() <= 512 && c.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or_else(denied)?;
        if owner != self.session.actor().map(|a| a.id) {
            return Err(denied());
        }
        let profile = self
            .provider
            .exchange(&self.callback, code.to_owned(), verifier)
            .await?;
        let mut tx = self.auth.pool.begin_write().await?;
        let id = match owner {
            Some(_) => self.auth.actor_on(&mut tx, self.session).await?.id,
            None => self.subject(&mut tx, profile.id).await?,
        };
        let version = self
            .auth
            .lock_active(&mut tx, id)
            .await?
            .ok_or_else(denied)?;
        let saved = db::query(format!(
            "UPDATE nuages_github_flow
             SET subject_id = ?, handle = ?, target_id = ?, auth_version = ?, ticket = ?
             WHERE session_key = ? AND site_key = ? AND state_hash = ?
             AND verifier IS NULL AND ticket IS NULL AND expires_at > {}",
            tx.dialect().now()
        ))
        .bind(profile.id)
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
            return Err(denied());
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
        .ok_or_else(denied)?;
        if owner != self.session.actor().map(|a| a.id) {
            return Err(denied());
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
        let owner = action.owner(self.session)?;
        if ticket.len() != 64 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(denied());
        }
        match (owner, password) {
            (Some(id), Some(password)) => self.auth.verify_current_password(id, password).await?,
            (None, None) => {}
            _ => return Err(Error::Invalid("GitHub confirmation fields")),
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
            .ok_or_else(denied)?;
        // Lock the principal before any session or proof rows. Recheck that
        // the exact confirmation survived waiting for this lock.
        if expected != owner
            || owner.is_some_and(|uid| uid != id)
            || self.auth.lock_active(&mut tx, id).await? != Some(version)
        {
            return Err(denied());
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
            return Err(denied());
        }
        let (session, operation) = match action {
            Action::Login => {
                if self.subject(&mut tx, subject).await? != id {
                    return Err(denied());
                }
                let actor = self.auth.actor_by_id(&mut tx, id).await?;
                if actor.is_staff() && self.auth.config.staff_mfa_enabled() {
                    return Err(Error::field("", "github_local_mfa"));
                }
                let session = self
                    .auth
                    .rotate_session(&mut tx, self.session, actor)
                    .await?;
                (Some(session), "github.login")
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
                        Error::Duplicate => denied(),
                        other => other,
                    });
                }
                self.auth.invalidate(&mut tx, id).await?;
                (None, "github.linked")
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
            return Err(denied());
        }
        self.auth.invalidate(&mut tx, id).await?;
        let event = accounts::audit(&mut tx, Some(id), None, None, "github.unlinked").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(())
    }
}
