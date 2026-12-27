//! Only an explicit POST can turn an unlinked subject into an account.
//! The verified address never authenticates an existing local principal.
mod verification;

use super::{
    Action, Conn, Contact, Error, Flow, Key, Result, Session, accounts, db, digest, token,
};
use crate::auth::{credentials::NO_PASSWORD, email};

type Target = (Option<i64>, Option<i64>);

pub(super) fn suggestion(ticket: &str) -> String {
    format!(
        "member-{}",
        hex::encode(&digest("social-name", ticket)[..6])
    )
}

impl Flow<'_> {
    fn registration_open(&self) -> Result<()> {
        if !self.auth.config.allows_social_signup() || self.session.actor().is_some() {
            return Err(self.provider.kind.denied());
        }
        Ok(())
    }

    pub(super) async fn target(&self, conn: &mut Conn, id: i64) -> Result<Target> {
        let version = self
            .auth
            .lock_active(conn, id)
            .await?
            .ok_or_else(|| self.provider.kind.denied())?;
        Ok((Some(id), Some(version)))
    }

    /// Select a destination only after verifying the address. A hint from an
    /// untrusted provider must not disclose whether a mailbox has an account.
    pub(super) async fn enrollment(
        &self,
        conn: &mut Conn,
        state: &[u8],
        contact: Option<Contact>,
    ) -> Result<Target> {
        self.registration_open()?;
        let contact = contact.and_then(|c| {
            email::canonical(&c.address)
                .ok()
                .map(|v| (v, c.authoritative))
        });
        let (action, address, target) = match contact {
            Some((address, true)) => {
                let (action, target) = self.destination(conn, &address).await?;
                // A username-only site can offer a link to an existing
                // verified address without acquiring a new recovery address.
                let retain = self.auth.config.email_login() || matches!(action, Action::Connect);
                (action, retain.then_some(address), target)
            }
            hint if self.auth.config.email_login() => {
                (Action::Email, hint.map(|(v, _)| v), (None, None))
            }
            _ => (Action::Signup, None, (None, None)),
        };
        let updated = db::query(
            "UPDATE nuages_social_intent SET purpose = ?, address = ?
             WHERE state_hash = ? AND purpose = 'login'",
        )
        .bind(action.purpose())
        .bind(address)
        .bind(state)
        .execute(conn)
        .await?;
        if updated.rows_affected() != 1 {
            return Err(self.provider.kind.denied());
        }
        Ok(target)
    }

    async fn destination(&self, conn: &mut Conn, address: &str) -> Result<(Action, Target)> {
        match self.auth.email_owner_on(conn, address).await? {
            Some(id) => Ok((Action::Connect, self.target(conn, id).await?)),
            None => Ok((Action::Signup, (None, None))),
        }
    }

    pub(super) async fn attach(&self, conn: &mut Conn, subject: Key, id: i64) -> Result<()> {
        let table = self.provider.kind.storage().identity();
        let insert = db::query(format!(
            "INSERT INTO {table} (site_key, subject_id, user_id) VALUES (?, ?, ?)"
        ))
        .bind(self.site.as_slice());
        subject.bind(insert).bind(id).execute(conn).await?;
        Ok(())
    }

    pub(crate) async fn signup_for(
        &self,
        ticket: &str,
        username: Option<&str>,
        ctx: &crate::Context,
        fields: &crate::input::Fields,
    ) -> Result<(Session, String)> {
        self.registration_open()?;
        let profile = self.auth.prepare_profile(Some((ctx, fields)))?;
        let username = (self.auth.config.identifier)(username.unwrap_or(&suggestion(ticket)));
        if !accounts::valid_name(&username)
            || (self.auth.config.email_login() && username.contains('@'))
        {
            return Err(Error::field("username", "invalid_username"));
        }
        let mut tx = self.auth.pool.begin_write().await?;
        let kind = self.provider.kind;
        let store = kind.storage();
        let flows = store.flow();
        let now = tx.dialect().now();
        let row = db::query(format!(
            "SELECT f.state_hash, f.subject_id, i.address FROM {flows} f
             JOIN nuages_social_intent i ON f.state_hash = i.state_hash
             WHERE f.session_key = ? AND f.site_key = ? AND f.ticket = ?
               AND f.owner_id IS NULL AND f.target_id IS NULL AND f.expires_at > {now}
               AND i.purpose = 'signup'{}",
            tx.dialect().for_update()
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(ticket)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| kind.denied())?;
        let address: Option<String> = row.try_get("address")?;
        if self.auth.config.email_login() && address.is_none() {
            return Err(kind.denied());
        }
        let subject = store.read(&row)?;
        // The unique address and subject constraints decide concurrent signups.
        // A losing request cannot leave an unattached account or link the winner.
        if self.subject(&mut tx, subject).await?.is_some() {
            return Err(kind.denied());
        }
        if let Some(address) = &address
            && self.auth.email_owner_on(&mut tx, address).await?.is_some()
        {
            return Err(Error::Conflict("social_signup_changed"));
        }
        self.consume(&mut tx, &row, ticket).await?;
        let actor = self
            .auth
            .insert_user(&mut tx, username, NO_PASSWORD.into(), "social.signup")
            .await?;
        let id = actor.id;
        let bound = if let Some(address) = address {
            self.auth.bind_verified(&mut tx, id, &address).await?
        } else {
            None
        };
        self.attach(&mut tx, subject, id).await?;
        let linked = accounts::audit(&mut tx, Some(id), None, None, kind.names().linked).await?;
        let version = self
            .auth
            .lock_active(&mut tx, id)
            .await?
            .ok_or(Error::Storage)?;
        let session = self
            .auth
            .rotate_session(&mut tx, self.session, actor)
            .await?;
        let access = self.auth.access(self.origin, &session);
        let key = access.issue_on(&mut tx, id, version).await?;
        access.mark_recent(&mut tx, id, version).await?;
        let issued = accounts::audit(&mut tx, Some(id), None, None, "recovery_key.issued").await?;
        crate::auth::profile::finish(tx, session.actor().ok_or(Error::Internal)?, profile).await?;
        if let Some(event) = bound {
            event.committed();
        }
        linked.committed();
        issued.committed();
        Ok((session, key))
    }
}
