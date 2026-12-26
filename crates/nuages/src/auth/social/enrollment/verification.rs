//! Provider hints never claim a mailbox. A submitted email token is useful
//! only in the initiating browser, at the original provider and site.
use super::{Error, Flow, Result, db, digest, email, token};
use crate::auth::ResetMail;

impl Flow<'_> {
    fn can_verify(&self) -> Result<()> {
        self.registration_open()?;
        if !self.auth.config.verification_enabled() {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn request_email(
        &self,
        ticket: &str,
        address: &str,
        text: Option<crate::auth::LinkText>,
    ) -> Result<()> {
        self.can_verify()?;
        let address = email::canonical(address)?;
        let flows = self.provider.kind.storage().flow();
        let state = db::query_scalar::<Vec<u8>>(format!(
            "SELECT f.state_hash FROM {flows} f JOIN nuages_social_intent i ON i.state_hash = f.state_hash
             WHERE f.session_key = ? AND f.site_key = ? AND f.ticket = ? AND f.owner_id IS NULL
             AND i.purpose = 'email' AND f.expires_at > {}",
            self.auth.pool.dialect().now()
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(ticket)
        .fetch_optional(&self.auth.pool)
        .await?
        .ok_or_else(|| self.provider.kind.denied())?;
        let delivery = self.auth.reserve_mail()?;
        self.auth.attempt("signup-address", &address).await?;
        let secret = token()?;
        let mut tx = self.auth.pool.begin_write().await?;
        // Re-sending replaces both the old ticket and the old email proof.
        let changed = db::query(format!(
            "UPDATE {flows} SET ticket = ? WHERE state_hash = ? AND session_key = ?
             AND site_key = ? AND ticket = ? AND expires_at > {}",
            tx.dialect().now()
        ))
        .bind(token()?)
        .bind(&state[..])
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(ticket)
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(self.provider.kind.denied());
        }
        let saved = db::query(
            "UPDATE nuages_social_intent SET email_proof = ?, address = ?
          WHERE state_hash = ? AND purpose = 'email'",
        )
        .bind(digest("social-email", &secret).as_slice())
        .bind(&address)
        .bind(state)
        .execute(&mut *tx)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(self.provider.kind.denied());
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;

        let provider = self.provider.kind.slug();
        let page = format!("/auth/{provider}/verify/");
        let custom = self.auth.config.verification_url.as_deref();
        let mut mail = ResetMail::new(address, secret, self.origin, custom.unwrap_or(&page), true);
        if custom.is_some() {
            mail.provider = Some(provider);
        }
        delivery.deliver(Some(mail), text).await
    }

    async fn find_verification(
        &self,
        conn: &mut super::Conn,
        secret: &str,
    ) -> Result<(Vec<u8>, String, String)> {
        self.can_verify()?;
        let invalid = || Error::field("token", "invalid_email_token");
        if secret.len() != 64 || !secret.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let proof = digest("social-email", secret);
        let flows = self.provider.kind.storage().flow();
        db::query_as::<(Vec<u8>, String, String)>(format!(
            "SELECT f.state_hash,i.address,f.ticket FROM {flows} f
             JOIN nuages_social_intent i ON i.state_hash = f.state_hash
             WHERE f.session_key = ? AND f.site_key = ? AND f.owner_id IS NULL
             AND f.expires_at > {} AND i.purpose = 'email' AND i.email_proof = ?",
            conn.dialect().now()
        ))
        .bind(self.key.as_slice())
        .bind(self.site.as_slice())
        .bind(proof.as_slice())
        .fetch_optional(conn)
        .await?
        .ok_or_else(invalid)
    }

    pub(crate) async fn check_verification(&self, secret: &str) -> Result<()> {
        let mut conn = self.auth.pool.acquire().await?;
        self.find_verification(&mut conn, secret).await.map(|_| ())
    }

    pub(crate) async fn verify_email(&self, secret: &str) -> Result<()> {
        let invalid = || Error::field("token", "invalid_email_token");
        let mut tx = self.auth.pool.begin_write().await?;
        let (state, address, ticket) = self.find_verification(&mut tx, secret).await?;
        let flows = self.provider.kind.storage().flow();
        let proof = digest("social-email", secret);
        let (next, (id, version)) = self.destination(&mut tx, &address).await?;
        let changed = db::query(format!(
            "UPDATE {flows} SET ticket = ?, target_id = ?, auth_version = ?
             WHERE state_hash = ? AND ticket = ? AND expires_at > {}",
            tx.dialect().now()
        ))
        .bind(token()?)
        .bind(id)
        .bind(version)
        .bind(state.as_slice())
        .bind(ticket)
        .execute(&mut *tx)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(invalid());
        }
        let used = db::query(
            "UPDATE nuages_social_intent SET purpose = ?, email_proof = NULL
             WHERE state_hash = ? AND purpose = 'email' AND email_proof = ?",
        )
        .bind(next.purpose())
        .bind(state)
        .bind(proof.as_slice())
        .execute(&mut *tx)
        .await?;
        if used.rows_affected() != 1 {
            return Err(invalid());
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }
}
