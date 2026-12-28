//! A single bounded reader for local authentication, recovery and MFA preflight.
//! Hashes describe their own work. The application's write choice is independent.

use std::{collections::BTreeSet, num::NonZeroU32, sync::Arc};

use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::{Error as HashError, Ident, Output, ParamsString, SaltString},
};
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA256};

use super::{Accounts, Error, NO_PASSWORD, Result, invalid_credentials, random_bytes};

// Keep the previous write profile during the reader rollout. These values
// remain independent of the selected writer, including on rollback.
const LEGACY_MEMORY_KIB: u32 = 19 * 1024;
const LEGACY_PASSES: u32 = 2;
const COMPACT_MEMORY_KIB: u32 = 7 * 1024;
const COMPACT_PASSES: u32 = 5;
const SALT_LEN: usize = 16;
const OUTPUT_LEN: usize = 32;
const PBKDF2_ID: Ident<'static> = Ident::new_unwrap("pbkdf2-sha256");
const PBKDF2_ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

/// Storage for newly set local passwords. This never changes which Nuages
/// credentials an application can read. Values are selected by the application
/// at startup and never taken from an HTTP request.
///
/// Use [Accounts::password_profile] when changing writers and opt in separately
/// to [Accounts::rehash_from] when all processes support the new format.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
#[non_exhaustive]
pub enum PasswordProfile {
    /// Argon2id v19, 7 MiB of memory, five passes, one lane.
    Argon2id7MiB,
    /// Argon2id v19, 19 MiB of memory, two passes, one lane.
    #[default]
    Argon2id19MiB,
    /// PBKDF2-HMAC-SHA256, 600,000 iterations and 32 output bytes.
    /// This uses a PHC string. Django imports require separate conversion support.
    Pbkdf2Sha256,
}

#[derive(Clone, Default)]
pub(in crate::auth) struct PasswordPolicy {
    pub(super) write: PasswordProfile,
    migrate: Arc<BTreeSet<PasswordProfile>>,
}

impl Accounts {
    /// Choose the profile for new passwords, including signup and recovery.
    /// No bulk rewrite is performed. Deploy readers of the new format to all
    /// services, including rollback binaries, before enabling its writer.
    #[must_use]
    pub fn password_profile(mut self, profile: PasswordProfile) -> Self {
        self.password_policy.write = profile;
        self
    }

    /// Rewrite this source profile using the selected writer after a successful
    /// login. Repeat for multiple sources. A profile never migrates to itself.
    /// Older P66 credentials continue to receive their existing format upgrade
    /// unless their family is explicitly migrating to another writer.
    #[must_use]
    pub fn rehash_from(mut self, source: PasswordProfile) -> Self {
        Arc::make_mut(&mut self.password_policy.migrate).insert(source);
        self
    }
}

impl PasswordProfile {
    pub(super) fn encode(self, password: &str) -> Result<String> {
        let bytes = random_bytes::<SALT_LEN>()?;
        let salt = SaltString::encode_b64(&bytes).map_err(|_| Error::Internal)?;
        match self {
            Self::Pbkdf2Sha256 => {
                let mut key = [0u8; OUTPUT_LEN];
                pbkdf2::derive(
                    PBKDF2_HMAC_SHA256,
                    PBKDF2_ROUNDS,
                    &bytes,
                    password.as_bytes(),
                    &mut key,
                );
                let mut params = ParamsString::new();
                params
                    .add_decimal("i", PBKDF2_ROUNDS.get())
                    .map_err(|_| Error::Internal)?;
                params
                    .add_decimal("l", OUTPUT_LEN as u32)
                    .map_err(|_| Error::Internal)?;
                Ok(PasswordHash {
                    algorithm: PBKDF2_ID,
                    version: None,
                    params,
                    salt: Some(salt.as_salt()),
                    hash: Some(Output::new(&key).map_err(|_| Error::Internal)?),
                }
                .to_string())
            }
            Self::Argon2id7MiB => encode_argon(password, &salt, COMPACT_MEMORY_KIB, COMPACT_PASSES),
            Self::Argon2id19MiB => encode_argon(password, &salt, LEGACY_MEMORY_KIB, LEGACY_PASSES),
        }
    }
}

fn encode_argon(password: &str, salt: &SaltString, memory: u32, passes: u32) -> Result<String> {
    let params = Params::new(memory, passes, 1, Some(OUTPUT_LEN)).map_err(|_| Error::Internal)?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(password.as_bytes(), salt)
        .map(|hash| hash.to_string())
        .map_err(|_| Error::Internal)
}

enum Credential<'a> {
    Argon2id {
        hash: PasswordHash<'a>,
        profile: PasswordProfile,
        refresh: bool,
    },
    Pbkdf2 {
        salt: [u8; SALT_LEN],
        hash: Output,
    },
}

impl<'a> Credential<'a> {
    // Only the exact reserved value disables a credential. Parse all costs
    // before invoking a hasher. In particular, never form the cross product
    // of the allowed 19 MiB P66 memory bound and the new five-pass bound.
    fn read(stored: &'a str) -> Result<Option<Self>> {
        if stored == NO_PASSWORD {
            return Ok(None);
        }
        let hash = PasswordHash::new(stored).map_err(|_| Error::Storage)?;
        if hash.hash.as_ref().is_none_or(|v| v.len() != OUTPUT_LEN) {
            return Err(Error::Storage);
        }
        let mut buffer = [0u8; 64];
        let salt = hash
            .salt
            .ok_or(Error::Storage)?
            .decode_b64(&mut buffer)
            .map_err(|_| Error::Storage)?;
        if hash.algorithm == PBKDF2_ID {
            if hash.version.is_some()
                || hash.params.iter().count() != 2
                || hash.params.get_decimal("i") != Some(PBKDF2_ROUNDS.get())
                || hash.params.get_decimal("l") != Some(OUTPUT_LEN as u32)
            {
                return Err(Error::Storage);
            }
            return Ok(Some(Self::Pbkdf2 {
                salt: salt.try_into().map_err(|_| Error::Storage)?,
                hash: hash.hash.ok_or(Error::Storage)?,
            }));
        }
        if hash.algorithm != argon2::ARGON2ID_IDENT
            || hash.params.iter().count() != 3
            || hash.params.get_decimal("p") != Some(1)
        {
            return Err(Error::Storage);
        }
        let m = hash.params.get_decimal("m").ok_or(Error::Storage)?;
        let t = hash.params.get_decimal("t").ok_or(Error::Storage)?;
        let (profile, refresh) = if (m, t) == (COMPACT_MEMORY_KIB, COMPACT_PASSES)
            && hash.version == Some(19)
            && salt.len() == SALT_LEN
        {
            (PasswordProfile::Argon2id7MiB, false)
        } else if (Params::MIN_M_COST..=LEGACY_MEMORY_KIB).contains(&m)
            && (Params::MIN_T_COST..=LEGACY_PASSES).contains(&t)
            && matches!(hash.version, Some(16 | 19))
            && salt.len() >= argon2::MIN_SALT_LEN
        {
            (
                PasswordProfile::Argon2id19MiB,
                m < LEGACY_MEMORY_KIB
                    || t < LEGACY_PASSES
                    || hash.version != Some(19)
                    || salt.len() < argon2::RECOMMENDED_SALT_LEN,
            )
        } else {
            return Err(Error::Storage);
        };
        Ok(Some(Self::Argon2id {
            hash,
            profile,
            refresh,
        }))
    }

    fn verify(self, password: &str) -> Result<(PasswordProfile, bool)> {
        match self {
            Self::Argon2id {
                hash,
                profile,
                refresh,
            } => match Argon2::default().verify_password(password.as_bytes(), &hash) {
                Err(HashError::Password) => Err(invalid_credentials()),
                Err(_) => Err(Error::Storage),
                Ok(()) => Ok((profile, refresh)),
            },
            Self::Pbkdf2 { salt, hash } => {
                pbkdf2::verify(
                    PBKDF2_HMAC_SHA256,
                    PBKDF2_ROUNDS,
                    &salt,
                    password.as_bytes(),
                    hash.as_bytes(),
                )
                .map_err(|_| invalid_credentials())?;
                Ok((PasswordProfile::Pbkdf2Sha256, false))
            }
        }
    }
}

pub(in crate::auth) fn enabled(stored: &str) -> Result<bool> {
    Ok(Credential::read(stored)?.is_some())
}

impl PasswordPolicy {
    pub(super) fn verify(
        &self,
        password: &str,
        stored: Option<&str>,
        upgrade: bool,
    ) -> Result<Option<String>> {
        let Some(record) = stored.map(Credential::read).transpose()?.flatten() else {
            // Unknown and passwordless users both spend a current-profile operation.
            self.write.encode(password)?;
            return Err(invalid_credentials());
        };
        let (source, refresh) = record.verify(password)?;
        if upgrade {
            if source != self.write && self.migrate.contains(&source) {
                return self.write.encode(password).map(Some);
            }
            if refresh {
                return source.encode(password).map(Some);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phc_budget_is_checked_before_verification_and_old_profiles_upgrade() -> Result<()> {
        let password = crate::auth::token()?;
        let salt =
            SaltString::encode_b64(&random_bytes::<SALT_LEN>()?).map_err(|_| Error::Internal)?;
        let previous = encode_argon(&password, &salt, LEGACY_MEMORY_KIB, 1)?;
        for value in [
            previous.replace("p=1", "p=2"),
            previous.replace("t=1", "t=3"),
            previous.replace("t=1", "t=5"),
            previous.replace("m=19456", "m=19457"),
            previous.replace("v=19", "v=20"),
            previous.replace("argon2id", "argon2i"),
        ] {
            assert!(matches!(enabled(&value), Err(Error::Storage)));
        }
        let policy = PasswordPolicy::default();
        let current = policy
            .verify(&password, Some(&previous), true)?
            .expect("P66 refresh");
        assert!(current.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(policy.verify(&password, Some(&current), true)?.is_none());
        Ok(())
    }

    #[test]
    fn stored_algorithms_are_bounded_independently_of_the_write_setting() -> Result<()> {
        let password = crate::auth::token()?;
        let compact = PasswordProfile::Argon2id7MiB.encode(&password)?;
        let pb = PasswordProfile::Pbkdf2Sha256.encode(&password)?;
        assert!(enabled(&compact)? && enabled(&pb)? && !enabled(NO_PASSWORD)?);
        for value in [
            compact.replace("m=7168", "m=7169"),
            compact.replace("t=5", "t=4"),
            compact.replace("v=19", "v=16"),
            pb.replace("600000", "600001"),
            pb.replace("l=32", "l=31"),
            pb.replace("l=32", "l=32,x=1"),
            pb.replace("$i=", "$v=1$i="),
            pb.replace("pbkdf2-sha256", "unsupported"),
            pb[..pb.len() - 4].to_owned(),
            pb.replace(pb.split('$').nth(3).unwrap(), "c2FsdA"),
            format!("{NO_PASSWORD}x"),
        ] {
            assert!(matches!(enabled(&value), Err(Error::Storage)));
        }
        assert!(pb.starts_with("$pbkdf2-sha256$i=600000,l=32$"));
        let stored = PasswordHash::new(&pb).map_err(|_| Error::Storage)?;
        let mut bytes = [0u8; SALT_LEN];
        let salt = stored.salt.unwrap().decode_b64(&mut bytes).unwrap();
        assert_eq!(salt.len(), SALT_LEN);
        assert!(
            pbkdf2::verify(
                PBKDF2_HMAC_SHA256,
                PBKDF2_ROUNDS,
                salt,
                password.as_bytes(),
                stored.hash.unwrap().as_bytes()
            )
            .is_ok()
        );
        Ok(())
    }
}
