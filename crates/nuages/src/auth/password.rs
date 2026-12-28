use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};

use subtle::ConstantTimeEq;
use tokio::{sync::Semaphore, task::spawn_blocking};

use super::{Accounts, Error, FieldError, Result, credentials::NO_PASSWORD, random_bytes};

mod storage;
pub use storage::PasswordProfile;
pub(super) use storage::{PasswordPolicy, enabled};

#[derive(Clone)]
pub(super) struct Passwords {
    policy: PasswordPolicy,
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
    pub fn new(accounts: &Accounts) -> Self {
        let (workers, queued) = (accounts.hash_workers, accounts.hash_queue);
        Self {
            policy: accounts.password_policy.clone(),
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
        let writer = self.policy.write;
        self.run(move || writer.encode(&password)).await
    }

    /// Generate a replacement only when the calling transaction can store it.
    pub async fn verify(
        &self,
        password: &str,
        stored: Option<String>,
        upgrade: bool,
    ) -> Result<Option<String>> {
        let password = password.to_owned();
        let policy = self.policy.clone();
        self.run(move || policy.verify(&password, stored.as_deref(), upgrade))
            .await
    }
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
        let hashes = Passwords::new(&Accounts::username().password_capacity(1, 0));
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
}
