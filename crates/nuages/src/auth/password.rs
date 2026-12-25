use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};

use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::{Error as HashError, SaltString},
};
use subtle::ConstantTimeEq;
use tokio::{sync::Semaphore, task::spawn_blocking};

use super::{Accounts, Error, FieldError, Result, credentials::NO_PASSWORD, random_bytes};

// PHC strings carry their own algorithm, version and work factors. Rehash
// older profiles after successful verification, never during a DB transaction.
// https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html
const MEMORY_KIB: u32 = 19 * 1024;
const ITERATIONS: u32 = 2;

#[derive(Clone)]
pub(super) struct Passwords {
    capacity: Arc<Semaphore>,
    workers: Arc<Semaphore>,
    rejected: Arc<AtomicU64>,
}

impl super::Auth {
    /// Cumulative password computations refused because both active and
    /// queued capacity were full. Shared by clones of this account service.
    /// This does not count wrong passwords, rate limits or storage errors.
    pub fn password_capacity_rejections(&self) -> u64 {
        self.passwords.rejected.load(Relaxed)
    }
}

impl Passwords {
    pub fn new(workers: u16, queued: u16) -> Self {
        Self {
            capacity: Arc::new(Semaphore::new(usize::from(workers) + usize::from(queued))),
            workers: Arc::new(Semaphore::new(usize::from(workers))),
            rejected: Arc::default(),
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let slot = self.capacity.clone().try_acquire_owned().map_err(|error| {
            if matches!(error, tokio::sync::TryAcquireError::NoPermits) {
                self.rejected.fetch_add(1, Relaxed);
            }
            Error::Unavailable
        })?;
        let worker = self
            .workers
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Unavailable)?;
        // A cancelled request cannot release a permit while its CPU work is still running.
        spawn_blocking(move || {
            let _permits = (slot, worker);
            work()
        })
        .await
        .map_err(|_| Error::Internal)?
    }

    pub async fn hash(&self, password: &str) -> Result<String> {
        let password = password.to_owned();
        self.run(move || encode(&password, MEMORY_KIB, ITERATIONS))
            .await
    }

    /// Unknown and passwordless accounts both spend one Argon2 operation
    /// and are denied, even if the caller submits the disabled marker.
    pub async fn verify(&self, password: &str, stored: Option<String>) -> Result<Option<String>> {
        let password = password.to_owned();
        self.run(move || {
            let Some((hash, upgrade)) = profile(stored.as_deref())? else {
                encode(&password, MEMORY_KIB, ITERATIONS)?;
                return Err(invalid_credentials());
            };
            match Argon2::default().verify_password(password.as_bytes(), &hash) {
                Err(HashError::Password) => return Err(invalid_credentials()),
                Err(_) => return Err(Error::Internal),
                Ok(()) => {}
            }
            if upgrade {
                return encode(&password, MEMORY_KIB, ITERATIONS).map(Some);
            }
            Ok(None)
        })
        .await
    }
}

/// Only the exact reserved value disables a credential. Corrupt or unsupported
/// PHC strings are never accepted as an opportunity to install a first password.
fn profile(stored: Option<&str>) -> Result<Option<(PasswordHash<'_>, bool)>> {
    let Some(value) = stored.filter(|value| *value != NO_PASSWORD) else {
        return Ok(None);
    };
    let hash = PasswordHash::new(value).map_err(|_| Error::Storage)?;
    let upgrade = check_profile(&hash)?;
    Ok(Some((hash, upgrade)))
}

pub(super) fn enabled(stored: &str) -> Result<bool> {
    Ok(profile(Some(stored))?.is_some())
}

// PasswordVerifier uses the parameters embedded in the database row. Check
// those before allocating, so an unsupported or corrupt PHC cannot exceed
// this service's per-worker cost. Only the single-lane Argon2id family used
// here is supported. Never replace a more expensive external profile.
fn check_profile(hash: &PasswordHash<'_>) -> Result<bool> {
    let memory = hash.params.get_decimal("m").ok_or(Error::Storage)?;
    let iterations = hash.params.get_decimal("t").ok_or(Error::Storage)?;
    if hash.algorithm != argon2::ARGON2ID_IDENT
        || !matches!(hash.version, Some(16 | 19))
        || hash.params.iter().count() != 3
        || hash.params.get_decimal("p") != Some(1)
        || !(Params::MIN_M_COST..=MEMORY_KIB).contains(&memory)
        || !(Params::MIN_T_COST..=ITERATIONS).contains(&iterations)
        || hash.hash.as_ref().is_none_or(|output| output.len() != 32)
    {
        return Err(Error::Storage);
    }
    let salt_len = hash
        .salt
        .ok_or(Error::Storage)?
        .decode_b64(&mut [0u8; 64])
        .map_err(|_| Error::Storage)?
        .len();
    if salt_len < argon2::MIN_SALT_LEN {
        return Err(Error::Storage);
    }
    Ok(memory < MEMORY_KIB
        || iterations < ITERATIONS
        || hash.version != Some(Version::V0x13.into())
        || salt_len < argon2::RECOMMENDED_SALT_LEN)
}

fn encode(password: &str, memory: u32, iterations: u32) -> Result<String> {
    let salt = SaltString::encode_b64(&random_bytes::<16>()?).map_err(|_| Error::Internal)?;
    let params = Params::new(memory, iterations, 1, Some(32)).map_err(|_| Error::Internal)?;
    let engine = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    engine
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| Error::Internal)
}

pub(super) fn invalid_credentials() -> Error {
    Error::field("username", "invalid_credentials")
}

impl Accounts {
    pub(super) fn check_password(&self, password: &str, confirmation: Option<&str>) -> Result<()> {
        let mut errors = Vec::new();
        if password.chars().count() < self.min_password {
            errors.push(
                FieldError::new("password", "password_too_short")
                    .with_params(serde_json::json!({"min": self.min_password})),
            );
        }
        if let Some(confirm) = confirmation
            && !bool::from(password.as_bytes().ct_eq(confirm.as_bytes()))
        {
            errors.push(FieldError::new("password_confirm", "password_mismatch"));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(Error::Validation(errors))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_full_capacity_increments_the_shared_rejection_counter() {
        let hashes = Passwords::new(1, 0);
        let observer = hashes.clone();
        let busy = hashes.capacity.clone().try_acquire_owned().unwrap();
        assert!(matches!(
            hashes.run(|| Ok(())).await,
            Err(Error::Unavailable)
        ));
        drop(busy);
        let result: Result<()> = hashes.run(|| Err(Error::Storage)).await;
        assert!(matches!(result, Err(Error::Storage)));
        assert_eq!(observer.rejected.load(Relaxed), 1);
    }

    #[tokio::test]
    async fn phc_budget_is_checked_before_verification_and_old_profiles_upgrade() -> Result<()> {
        let passwords = Passwords::new(1, 0);
        let password = super::super::token()?;
        let previous = encode(&password, MEMORY_KIB, 1)?;
        let invalid = previous.replace("p=1", "p=2");
        assert!(matches!(
            passwords.verify(&password, Some(invalid)).await,
            Err(Error::Storage)
        ));
        let excessive = previous.replace("t=1", "t=3");
        assert!(matches!(
            passwords.verify(&password, Some(excessive)).await,
            Err(Error::Storage)
        ));
        let current = passwords
            .verify(&password, Some(previous))
            .await?
            .expect("upgraded credential");
        let hash = PasswordHash::new(&current).map_err(|_| Error::Storage)?;
        assert!(!check_profile(&hash)?);
        Ok(())
    }
}
