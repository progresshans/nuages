//! Only a successful authentication of the existing account in the original
//! browser can carry a proposed link across the login session rotation.
//! Even then the user must explicitly approve a new ticket.
use super::{Auth, Conn, Error, Flow, Result, Session, db, digest, token};

impl Auth {
    pub(in crate::auth) async fn resume_connections(
        &self,
        conn: &mut Conn,
        previous: &Session,
        mut current: Session,
    ) -> Result<Session> {
        if previous.actor().is_some() || !self.config.allows_social_signup() {
            return Ok(current);
        }
        let id = current.actor().ok_or(Error::LoginRequired)?.id;
        for kind in self.config.social_providers() {
            let flows = kind.storage().flow();
            let moved = db::query(format!(
                "UPDATE {flows} SET session_key = ?, owner_id = ?, ticket = ?
                 WHERE session_key = ? AND owner_id IS NULL AND target_id = ?
                   AND auth_version = (SELECT auth_version FROM {} WHERE id = ? AND active = 1)
                   AND EXISTS (SELECT 1 FROM nuages_social_intent i
                        WHERE i.state_hash = {flows}.state_hash AND i.purpose = 'connect')
                   AND expires_at > {}",
                self.users.name(),
                conn.dialect().now()
            ))
            .bind(digest(kind.names().session, current.token()).as_slice())
            .bind(id)
            .bind(token()?)
            .bind(digest(kind.names().session, previous.token()).as_slice())
            .bind(id)
            .bind(id)
            .execute(&mut *conn)
            .await?;
            if moved.rows_affected() == 1 {
                current.resume.get_or_insert(kind);
            }
        }
        Ok(current)
    }
}

impl Flow<'_> {
    pub(super) async fn check_connection(
        &self,
        conn: &mut Conn,
        id: i64,
        row: &db::Row,
    ) -> Result<()> {
        if !self.auth.config.allows_social_signup()
            || self.auth.actor_on(conn, self.session).await?.id != id
        {
            return Err(self.provider.kind.denied());
        }
        let address: String = row.try_get("address")?;
        if self.auth.email_owner_on(conn, &address).await? != Some(id) {
            return Err(self.provider.kind.denied());
        }
        Ok(())
    }
}
