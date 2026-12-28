use subtle::ConstantTimeEq;

use super::{Accounts, Error, FieldError, Result, credentials::NO_PASSWORD, random_bytes};

mod capacity;
mod storage;
pub(super) use capacity::Limits;
pub use capacity::PasswordSnapshot;
pub use storage::PasswordProfile;
pub(super) use storage::{PasswordPolicy, enabled};

/// Effective per-Auth allocation on this host. A queued request does not
/// allocate an Argon2 workspace. Readers may still use the largest profile.
#[derive(serde::Serialize)]
pub(crate) struct PasswordCapacity {
    pub workers: u16,
    pub queue_capacity: Option<u16>,
    pub max_wait: Option<std::time::Duration>,
    pub peak_argon2_mib: u32,
}

#[derive(Clone)]
pub(super) struct Passwords {
    policy: PasswordPolicy,
    executor: capacity::Executor,
}

impl super::Auth {
    /// Limit, occupancy, wait and compute counters shared by all clones.
    pub fn password_snapshot(&self) -> PasswordSnapshot {
        self.passwords.executor.snapshot()
    }

    /// Total computations refused due to full or expired capacity, separate
    /// from invalid credentials, account limits and database failures.
    pub fn password_capacity_rejections(&self) -> u64 {
        let s = self.password_snapshot();
        s.rejected.saturating_add(s.timed_out)
    }
}

impl Passwords {
    pub fn new(accounts: &Accounts) -> Result<Self> {
        Ok(Self {
            policy: accounts.password_policy.clone(),
            executor: capacity::Executor::new(accounts.password_limits)?,
        })
    }

    pub async fn hash(&self, password: &str) -> Result<String> {
        let password = password.to_owned();
        let writer = self.policy.write;
        self.executor.run(move || writer.encode(&password)).await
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
        self.executor
            .run(move || policy.verify(&password, stored.as_deref(), upgrade))
            .await
    }
}

pub(super) fn invalid_credentials() -> Error {
    Error::field("username", "invalid_credentials")
}

impl Accounts {
    pub(crate) fn effective_password_capacity(&self) -> Result<PasswordCapacity> {
        let (workers, queue_capacity) = self.password_limits.resolve()?;
        Ok(PasswordCapacity {
            workers,
            queue_capacity,
            max_wait: self.password_limits.max_wait,
            peak_argon2_mib: u32::from(workers) * capacity::MIB_PER_JOB,
        })
    }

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
