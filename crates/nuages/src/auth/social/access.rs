//! Reauthentication is a short, single-use grant for this exact browser.
//! The original session alone cannot change a passwordless user's credentials.
use super::{Auth, Conn, Error, Flow, Kind, Result, Session, accounts, db, digest};
use serde::Serialize;

mod recovery;

pub(crate) struct Access<'a> {
    auth: &'a Auth,
    session: &'a Session,
    origin: &'a str,
}

#[derive(Serialize)]
pub(crate) struct Methods {
    pub(crate) has_password: bool,
    pub(crate) recent: bool,
    verified_email: Option<String>,
    has_recovery_key: bool,
    pub(crate) providers: Vec<Method>,
}

#[derive(Serialize)]
pub(crate) struct Method {
    pub(crate) slug: &'static str,
    label: &'static str,
    pub(crate) linked: bool,
    pub(crate) can_unlink: bool,
}

// A password value in a request is not itself evidence that it was verified.
pub(super) struct VerifiedPassword(i64);

impl Auth {
    pub(crate) fn access<'a>(&'a self, origin: &'a str, session: &'a Session) -> Access<'a> {
        Access {
            auth: self,
            session,
            origin,
        }
    }
}

impl Flow<'_> {
    pub(super) fn access(&self) -> Access<'_> {
        self.auth.access(self.origin, self.session)
    }

    pub(super) async fn linked_on(&self, conn: &mut Conn, id: i64) -> Result<bool> {
        let table = self.provider.kind.storage().identity();
        Ok(db::query_scalar::<i64>(format!(
            "SELECT user_id FROM {table} WHERE site_key = ? AND user_id = ?"
        ))
        .bind(self.site.as_slice())
        .bind(id)
        .fetch_optional(conn)
        .await?
        .is_some())
    }
}

impl Access<'_> {
    fn actor_id(&self) -> Result<i64> {
        self.session
            .actor()
            .map(|a| a.id)
            .ok_or(Error::LoginRequired)
    }

    fn selector(&self) -> Result<[u8; 32]> {
        let sites = self
            .auth
            .config
            .social_providers()
            .map(|kind| Ok(self.auth.social(kind, self.origin, self.session)?.site))
            .collect::<Result<Vec<_>>>()?;
        Ok(digest(
            "social-fresh",
            &serde_json::to_string(&(sites, self.session.token()))?,
        ))
    }

    pub(super) async fn mark_recent(&self, conn: &mut Conn, id: i64, version: i64) -> Result<()> {
        let key = self.selector()?;
        let now = conn.dialect().now();
        db::query(format!(
            "DELETE FROM nuages_social_fresh WHERE session_key = ? OR expires_at <= {now}"
        ))
        .bind(key.as_slice())
        .execute(&mut *conn)
        .await?;
        db::query(format!(
            "INSERT INTO nuages_social_fresh (session_key, user_id, auth_version, expires_at)
             VALUES (?, ?, ?, {now} + 300)"
        ))
        .bind(key.as_slice())
        .bind(id)
        .bind(version)
        .execute(conn)
        .await?;
        Ok(())
    }

    // Password verification runs outside locks. The caller still has to
    // revalidate the session and consume a matching grant inside the write.
    pub(super) async fn verify(&self, password: Option<&str>) -> Result<Option<VerifiedPassword>> {
        let id = self.actor_id()?;
        let Some(value) = password else {
            return Ok(None);
        };
        self.auth.verify_current_password(id, value).await?;
        Ok(Some(VerifiedPassword(id)))
    }

    pub(in crate::auth) async fn authorize_address_change(&self, conn: &mut Conn) -> Result<()> {
        self.authorize_on(conn, None).await.map(drop)
    }

    pub(super) async fn authorize_on(
        &self,
        conn: &mut Conn,
        verified: Option<VerifiedPassword>,
    ) -> Result<i64> {
        let id = self.auth.actor_on(conn, self.session).await?.id;
        if verified.is_some_and(|proof| proof.0 == id) {
            return Ok(id);
        }
        if self.auth.has_password_on(conn, id).await? {
            return Err(Error::field("password", "required"));
        }
        let consumed = db::query(format!(
            "DELETE FROM nuages_social_fresh WHERE session_key = ? AND user_id = ?
             AND auth_version = (SELECT auth_version FROM {} WHERE id = ?)
             AND expires_at > {}",
            self.auth.users.name(),
            conn.dialect().now()
        ))
        .bind(self.selector()?.as_slice())
        .bind(id)
        .bind(id)
        .execute(conn)
        .await?;
        if consumed.rows_affected() != 1 {
            return Err(Error::field("", "reauth_required"));
        }
        Ok(id)
    }

    async fn links(&self, conn: &mut Conn, id: i64) -> Result<Vec<Kind>> {
        let mut linked = Vec::new();
        for kind in self.auth.config.social_providers() {
            if self
                .auth
                .social(kind, self.origin, self.session)?
                .linked_on(conn, id)
                .await?
            {
                linked.push(kind);
            }
        }
        Ok(linked)
    }

    // Only actually configured sign-in methods count. An offline recovery key
    // or an identity for a different client cannot replace the last method.
    pub(super) async fn check_removal(
        &self,
        conn: &mut Conn,
        id: i64,
        removing: Kind,
    ) -> Result<()> {
        if self.auth.local_login_on(conn, id).await? {
            return Ok(());
        }
        if self.auth.config.staff_mfa_enabled()
            && self.session.actor().is_some_and(|a| a.is_staff())
            || !self
                .links(conn, id)
                .await?
                .iter()
                .any(|&kind| kind != removing)
        {
            return Err(Error::Conflict("last_login_method"));
        }
        Ok(())
    }

    pub(crate) async fn methods(&self) -> Result<Methods> {
        // The session, verified address and method status must describe one
        // snapshot even if another browser changes credentials concurrently.
        let mut tx = self
            .auth
            .pool
            .begin_with(db::TxMode::Snapshot, None)
            .await?;
        let actor = self.auth.reader_on(&mut tx, self.session).await?;
        let id = actor.id;
        let links = self.links(&mut tx, id).await?;
        let can_remove = self.auth.local_login_on(&mut tx, id).await?
            || (links.len() > 1 && !(actor.is_staff() && self.auth.config.staff_mfa_enabled()));
        let providers = self
            .auth
            .config
            .social_providers()
            .map(|kind| {
                let slug = kind.slug();
                let linked = links.contains(&kind);
                Method {
                    slug,
                    label: kind.label(),
                    linked,
                    can_unlink: linked && can_remove,
                }
            })
            .collect();
        let (recent, has_recovery_key) = db::query_as::<(bool, bool)>(format!(
            "SELECT EXISTS (SELECT 1 FROM nuages_social_fresh f WHERE f.session_key = ?
                      AND f.user_id = u.id AND f.auth_version = u.auth_version AND f.expires_at > {}),
                    EXISTS (SELECT 1 FROM nuages_social_recovery r
                        JOIN nuages_social_recovery_site s ON s.user_id = r.user_id
                        WHERE r.user_id = u.id AND r.auth_version = u.auth_version AND s.site_key = ?)
             FROM {} u WHERE u.id = ?",
            tx.dialect().now(),
            self.auth.users.name()
        ))
        .bind(self.selector()?.as_slice())
        .bind(self.recovery_site()?.as_slice())
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let methods = Methods {
            has_password: self.auth.has_password_on(&mut tx, id).await?,
            verified_email: self.auth.verified_address_on(&mut tx, id).await?,
            recent,
            has_recovery_key,
            providers,
        };
        tx.commit().await?;
        Ok(methods)
    }

    pub(crate) async fn set_password(&self, password: &str, confirm: &str) -> Result<()> {
        let id = self.actor_id()?;
        self.auth.config.check_password(password, Some(confirm))?;
        self.auth.attempt("first-password", &id.to_string()).await?;
        let hash = self.auth.passwords.hash(password).await?;
        let mut tx = self.auth.pool.begin_write().await?;
        self.authorize_on(&mut tx, None).await?;
        let event = self.auth.install_password_on(&mut tx, id, &hash).await?;
        if !self.auth.local_login_on(&mut tx, id).await? {
            return Err(Error::Conflict("local_login_required"));
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        event.committed();
        Ok(())
    }
}
