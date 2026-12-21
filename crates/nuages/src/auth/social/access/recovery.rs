//! A recovery key is a single-use offline credential. Only its verifier
//! survives the response. It neither creates a session nor resets staff MFA.
use super::{Access, Conn, Error, Result, accounts, db, digest};
use crate::auth::token;

fn invalid() -> Error {
    Error::field("recovery_key", "invalid_recovery_key")
}

impl Access<'_> {
    fn verifier(&self, key: &str) -> Result<[u8; 32]> {
        let config = &self.auth.config;
        Ok(digest(
            "social-recovery",
            &serde_json::to_string(&(
                self.origin,
                config.principal_table(),
                config.email_login(),
                key,
            ))?,
        ))
    }

    // Include the same relying-party coordinates in the status read. Never
    // infer that a pre-metadata key works here just because the user ID matches.
    pub(super) fn recovery_site(&self) -> Result<[u8; 32]> {
        let config = &self.auth.config;
        Ok(digest(
            "social-recovery-site",
            &serde_json::to_string(&(self.origin, config.principal_table(), config.email_login()))?,
        ))
    }

    /// The caller holds the principal lock. No other connection can rotate
    /// the same user's key between replacement and the required audit.
    pub(in crate::auth::social) async fn issue_on(
        &self,
        conn: &mut Conn,
        id: i64,
        version: i64,
    ) -> Result<String> {
        let key = token()?;
        db::query("DELETE FROM nuages_social_recovery WHERE user_id = ?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        db::query(
            "INSERT INTO nuages_social_recovery (user_id, verifier, auth_version) VALUES (?, ?, ?)",
        )
        .bind(id)
        .bind(self.verifier(&key)?.as_slice())
        .bind(version)
        .execute(&mut *conn)
        .await?;
        db::query("INSERT INTO nuages_social_recovery_site (user_id, site_key) VALUES (?, ?)")
            .bind(id)
            .bind(self.recovery_site()?.as_slice())
            .execute(conn)
            .await?;
        Ok(key)
    }

    pub(crate) async fn rotate_key(&self, password: Option<&str>) -> Result<String> {
        let verified = self.verify(password).await?;
        let mut tx = self.auth.pool.begin_write().await?;
        let id = self.authorize_on(&mut tx, verified).await?;
        let version = self
            .auth
            .lock_active(&mut tx, id)
            .await?
            .ok_or(Error::LoginRequired)?;
        let key = self.issue_on(&mut tx, id, version).await?;
        let event = accounts::audit(&mut tx, Some(id), None, None, "recovery_key.issued").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(key)
    }

    pub(crate) async fn recover(&self, key: &str, password: &str, confirm: &str) -> Result<i64> {
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        self.auth
            .attempt("recover-browser", self.session.token())
            .await?;
        self.auth.config.check_password(password, Some(confirm))?;
        // Reject missing, stale and revoked keys before spending Argon2 resources.
        let verifier = self.verifier(key)?;
        let (id, version) = db::query_as::<(i64, i64)>(format!(
            "SELECT r.user_id, r.auth_version FROM nuages_social_recovery r
             JOIN {} u ON u.id = r.user_id AND u.auth_version = r.auth_version
             WHERE r.verifier = ? AND u.active = 1",
            self.auth.users.name()
        ))
        .bind(verifier.as_slice())
        .fetch_optional(&self.auth.pool)
        .await?
        .ok_or_else(invalid)?;
        let hash = self.auth.passwords.hash(password).await?;
        let mut tx = self.auth.pool.begin_write().await?;
        if self.auth.lock_active(&mut tx, id).await? != Some(version) {
            return Err(invalid());
        }
        let used = db::query(
            "DELETE FROM nuages_social_recovery
             WHERE user_id = ? AND auth_version = ? AND verifier = ?",
        )
        .bind(id)
        .bind(version)
        .bind(verifier.as_slice())
        .execute(&mut *tx)
        .await?;
        if used.rows_affected() != 1 {
            return Err(invalid());
        }
        db::query(
            self.auth
                .users
                .sql("UPDATE nuages_user SET password_hash = ? WHERE id = ?"),
        )
        .bind(hash)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if !self.auth.local_login_on(&mut tx, id).await? {
            return Err(invalid());
        }
        self.auth.invalidate(&mut tx, id).await?;
        let event = accounts::audit(&mut tx, Some(id), None, None, "recovery_key.used").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(id)
    }
}
