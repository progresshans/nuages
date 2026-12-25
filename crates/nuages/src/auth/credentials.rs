//! Local login credentials share the existing principal and revocation
//! generation with external identities. No change to installed DDL is needed.
use super::{Auth, Conn, Error, Result, accounts, db, email, password};

#[cfg(all(test, feature = "sqlite"))]
mod tests;

// Outside the PHC grammar. Keep this exact value stable across deployments.
pub(super) const NO_PASSWORD: &str = "!nuages:no-local-password:v1";

impl Auth {
    pub(super) async fn has_password_on(&self, conn: &mut Conn, id: i64) -> Result<bool> {
        let stored = db::query_scalar::<String>(
            self.users
                .sql("SELECT password_hash FROM nuages_user WHERE id = ?"),
        )
        .bind(id)
        .fetch_one(conn)
        .await?;
        password::enabled(&stored)
    }

    // Task readers authorize the current resource and membership in this
    // same snapshot. A disabled principal is different from a missing email.
    pub(crate) async fn active_recipient_on(
        &self,
        conn: &mut Conn,
        id: i64,
    ) -> Result<Option<String>> {
        Ok(db::query_scalar::<Option<String>>(
            self.users
                .sql("SELECT verified_email FROM nuages_user WHERE id = ? AND active = 1"),
        )
        .bind(id)
        .fetch_one(conn)
        .await?)
    }

    pub(super) async fn verified_address_on(
        &self,
        conn: &mut Conn,
        id: i64,
    ) -> Result<Option<String>> {
        Ok(db::query_scalar::<String>(self.users.sql(
            "SELECT verified_email FROM nuages_user WHERE id = ? AND verified_email IS NOT NULL",
        ))
        .bind(id)
        .fetch_optional(conn)
        .await?)
    }

    /// Decide whether the configured local login can still identify this
    /// principal. Callers changing credentials or roles hold its write lock.
    pub(super) async fn local_login_on(&self, conn: &mut Conn, id: i64) -> Result<bool> {
        let row = db::query_as::<(String, String, Option<String>)>(self.users.sql(
            "SELECT password_hash, username, verified_email FROM nuages_user WHERE id = ? AND active = 1",
        ))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
        let Some((hash, name, address)) = row else {
            return Ok(false);
        };
        if !password::enabled(&hash)? {
            return Ok(false);
        }
        let owner = if self.config.email_login() {
            let Some(address) = address.and_then(|v| email::canonical(&v).ok()) else {
                return Ok(false);
            };
            self.email_owner_on(conn, &address).await?
        } else {
            self.lookup_id(conn, &self.login_name(&name), false).await?
        };
        Ok(owner == Some(id))
    }

    /// Install a first password only after the caller has authenticated the
    /// owner. The caller owns the transaction, policy checks and hashing.
    pub(super) async fn install_password_on(
        &self,
        conn: &mut Conn,
        id: i64,
        hash: &str,
    ) -> Result<accounts::SecurityChange> {
        if !password::enabled(hash)? {
            return Err(Error::Invalid("missing password hash"));
        }
        let updated = db::query(self.users.sql(
            "UPDATE nuages_user SET password_hash = ?
             WHERE id = ? AND active = 1 AND password_hash = ?",
        ))
        .bind(hash)
        .bind(id)
        .bind(NO_PASSWORD)
        .execute(&mut *conn)
        .await?;
        if updated.rows_affected() != 1 {
            if self.lock_active(conn, id).await?.is_none() {
                return Err(Error::LoginRequired);
            }
            if self.has_password_on(conn, id).await? {
                return Err(Error::Conflict("password_already_set"));
            }
            return Err(Error::Storage);
        }
        self.invalidate(conn, id).await?;
        accounts::audit(conn, Some(id), None, None, "password.installed").await
    }
}
