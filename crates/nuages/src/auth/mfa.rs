//! Staff-only authentication. A trusted operator provisions the first
//! device. New factors do not take effect until possession has been shown.
use super::{Accounts, Auth, Conn, Error, Result, accounts, db, digest, random_bytes};
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use std::sync::Arc;
use totp_rs::{Builder, Secret, Totp};
use zeroize::Zeroizing;

pub(super) struct Settings {
    issuer: String,
    key: Zeroizing<[u8; 32]>,
    pub(super) lifetime: u32,
}

impl Accounts {
    /// Require a password and an authenticator code (or a one-time recovery
    /// code) for browser sign-in as staff. Provide a deployment-specific
    /// 32-byte encryption key, kept outside the database, and a non-sliding
    /// reauthentication interval in seconds.
    #[must_use]
    pub fn staff_mfa(mut self, issuer: &str, key: [u8; 32], seconds: u32) -> Self {
        self.staff_factor = Some(Arc::new(Settings {
            issuer: issuer.into(),
            key: Zeroizing::new(key),
            lifetime: seconds,
        }));
        self
    }
}

impl Settings {
    pub(super) fn validate(&self) -> Result<()> {
        if self.issuer.trim().is_empty()
            || self.issuer.contains(':')
            || self.issuer.chars().any(char::is_control)
            || self.lifetime == 0
        {
            return Err(Error::Schema("staff MFA requires an authenticator issuer without colons and a positive session lifetime".into()));
        }
        Ok(())
    }
    fn authenticator(&self, name: &str, key: Secret) -> Result<Totp> {
        Builder::new()
            .with_secret(key)
            .with_issuer(Some(self.issuer.clone()))
            .with_account_name(name.replace(':', "-"))
            .with_skew(1)
            .build()
            .map_err(|_| Error::Invalid("invalid authenticator label"))
    }

    fn cipher(&self) -> Result<LessSafeKey> {
        let key = UnboundKey::new(&aead::CHACHA20_POLY1305, self.key.as_ref())
            .map_err(|_| Error::Internal)?;
        Ok(LessSafeKey::new(key))
    }
    fn seal(&self, context: &[u8], secret: &Secret) -> Result<Vec<u8>> {
        let nonce = random_bytes::<12>()?;
        let mut buffer = Zeroizing::new(secret.as_bytes().to_vec());
        let tag = self
            .cipher()?
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(context),
                &mut buffer,
            )
            .map_err(|_| Error::Internal)?;
        let mut output = nonce.to_vec();
        output.extend_from_slice(&buffer);
        output.extend_from_slice(tag.as_ref());
        Ok(output)
    }
    fn open(&self, context: &[u8], sealed: Vec<u8>) -> Result<Secret> {
        let mut bytes = Zeroizing::new(sealed);
        let (nonce, body) = bytes.split_at_mut_checked(12).ok_or(Error::Storage)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| Error::Storage)?;
        let secret = self
            .cipher()?
            .open_in_place(nonce, Aad::from(context), body)
            .map_err(|_| Error::Storage)?;
        Ok(Secret::new_stack(
            secret.try_into().map_err(|_| Error::Storage)?,
        ))
    }
}

// These values are deliberately not Debug, Clone or Serialize.
#[must_use]
pub struct StaffEnrollment {
    owner: Arc<()>,
    user: i64,
    version: i64,
    deadline: i64,
    device: Totp,
}
impl StaffEnrollment {
    /// Transfer to the intended employee's authenticator over a private channel.
    pub fn provisioning_uri(&self) -> Result<String> {
        self.device
            .to_url()
            .map_err(|_| Error::Invalid("authenticator URI"))
    }
    pub fn secret_base32(&self) -> String {
        self.device.secret().to_base32()
    }
}

#[must_use]
pub struct RecoveryCodes(Zeroizing<Vec<String>>);
impl RecoveryCodes {
    /// Display once to the verified owner, for private offline storage.
    pub fn codes(&self) -> &[String] {
        &self.0
    }
}

fn invalid() -> Error {
    Error::field("factor", "invalid_factor")
}

async fn now(conn: &mut Conn) -> Result<i64> {
    Ok(
        db::query_scalar::<i64>(format!("SELECT {}", conn.dialect().now()))
            .fetch_one(conn)
            .await?,
    )
}
fn counter(device: &Totp, code: &str, now: i64) -> Result<i64> {
    if code.len() != 6 || !code.bytes().all(|v| v.is_ascii_digit()) {
        return Err(invalid());
    }
    let step = device
        .check(code, u64::try_from(now).map_err(|_| Error::Storage)?)
        .ok_or_else(invalid)?;
    i64::try_from(step).map_err(|_| Error::Storage)
}

impl Auth {
    fn staff_factor(&self) -> Result<&Settings> {
        self.config.staff_factor.as_deref().ok_or(Error::Forbidden)
    }
    fn device_scope(&self, user: i64) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            "nuages-staff-v1",
            self.config.principal_table(),
            &self.staff_factor()?.issuer,
            user,
        ))?)
    }

    /// Trusted local provisioning, including replacement after device loss.
    /// No authentication endpoint accepts a user id to invoke this method.
    pub async fn begin_staff_mfa(&self, id: i64) -> Result<StaffEnrollment> {
        let settings = self.staff_factor()?;
        let mut tx = self.pool.begin_write().await?;
        let version = self
            .lock_active(&mut tx, id)
            .await?
            .ok_or(Error::NotFound)?;
        let actor = self.actor_by_id(&mut tx, id).await?;
        if !actor.is_staff() {
            return Err(Error::Forbidden);
        }
        let deadline = now(&mut tx).await? + i64::from(self.config.reset_ttl);
        tx.rollback().await?;
        let device = settings.authenticator(&actor.username, Secret::new_stack(random_bytes()?))?;
        Ok(StaffEnrollment {
            owner: self.enrollment_owner.clone(),
            user: id,
            version,
            deadline,
            device,
        })
    }

    /// Confirm one pending device. A newer grant change or successful setup
    /// invalidates every earlier enrollment. A failed confirmation leaves the
    /// previous factor, recovery codes and active sessions intact.
    pub async fn confirm_staff_mfa(
        &self,
        pending: StaffEnrollment,
        code: &str,
    ) -> Result<RecoveryCodes> {
        let settings = self.staff_factor()?;
        if !Arc::ptr_eq(&self.enrollment_owner, &pending.owner) {
            return Err(Error::Forbidden);
        }
        let id = pending.user;
        self.attempt("staff-setup", &id.to_string()).await?;
        let mut tx = self.pool.begin_write().await?;
        if self.lock_active(&mut tx, id).await? != Some(pending.version)
            || !self.actor_by_id(&mut tx, id).await?.is_staff()
        {
            return Err(Error::Forbidden);
        }
        let clock = now(&mut tx).await?;
        if clock >= pending.deadline {
            return Err(invalid());
        }
        let step = counter(&pending.device, code, clock)?;
        let sealed = settings.seal(&self.device_scope(id)?, pending.device.secret())?;
        db::query("DELETE FROM nuages_staff_device WHERE user_id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        db::query("INSERT INTO nuages_staff_device (user_id,sealed,last_counter) VALUES(?,?,?)")
            .bind(id)
            .bind(sealed)
            .bind(step)
            .execute(&mut *tx)
            .await?;
        let mut codes = Zeroizing::new(Vec::new());
        for _ in 0..8 {
            let value = hex::encode(random_bytes::<16>()?);
            db::query("INSERT INTO nuages_staff_recovery (user_id,verifier) VALUES(?,?)")
                .bind(id)
                .bind(digest("staff-recovery", &value).as_slice())
                .execute(&mut *tx)
                .await?;
            codes.push(value);
        }
        self.invalidate(&mut tx, id).await?;
        let record =
            accounts::audit(&mut tx, Some(id), None, None, "staff.factor_registered").await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        record.committed();
        Ok(RecoveryCodes(codes))
    }

    /// The caller holds the active principal lock and has verified the
    /// password. Return true if this sign-in must retire the previous device.
    pub(super) async fn verify_staff(&self, conn: &mut Conn, id: i64, code: &str) -> Result<bool> {
        let settings = self.staff_factor()?;
        if code.len() == 32 && code.bytes().all(|b| b.is_ascii_hexdigit()) {
            let consumed =
                db::query("DELETE FROM nuages_staff_recovery WHERE user_id=? AND verifier=?")
                    .bind(id)
                    .bind(digest("staff-recovery", code).as_slice())
                    .execute(&mut *conn)
                    .await?;
            if consumed.rows_affected() != 1 {
                return Err(invalid());
            }
            db::query("UPDATE nuages_staff_device SET sealed=NULL WHERE user_id=?")
                .bind(id)
                .execute(conn)
                .await?;
            return Ok(true);
        }
        let sealed = db::query_scalar::<Vec<u8>>(
            "SELECT sealed FROM nuages_staff_device WHERE user_id=? AND sealed IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(invalid)?;
        let secret = settings.open(&self.device_scope(id)?, sealed)?;
        let device = settings.authenticator("staff", secret)?;
        let step = counter(&device, code, now(conn).await?)?;
        let accepted = db::query(
            "UPDATE nuages_staff_device SET last_counter=? WHERE user_id=? AND last_counter<?",
        )
        .bind(step)
        .bind(id)
        .bind(step)
        .execute(conn)
        .await?;
        if accepted.rows_affected() != 1 {
            return Err(invalid());
        }
        Ok(false)
    }
}
