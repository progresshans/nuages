//! Browser proofs share one lifecycle. Keep the original numeric GitHub
//! identity key intact. OIDC subjects are opaque and scoped by issuer.
#[cfg(any(feature = "google", feature = "microsoft"))]
use super::{Error, digest};
use super::{Kind, Result, Subject, db};

#[derive(Clone, Copy)]
pub(super) enum Storage {
    #[cfg(feature = "github")]
    Github,
    #[cfg(any(feature = "google", feature = "microsoft"))]
    Oidc,
}

impl Kind {
    pub(super) fn storage(self) -> Storage {
        match self {
            #[cfg(feature = "github")]
            Self::Github => Storage::Github,
            #[cfg(any(feature = "google", feature = "microsoft"))]
            _ => Storage::Oidc,
        }
    }
}

impl Storage {
    pub(super) fn identity(self) -> &'static str {
        match self {
            #[cfg(feature = "github")]
            Self::Github => "nuages_github_identity",
            #[cfg(any(feature = "google", feature = "microsoft"))]
            Self::Oidc => "nuages_oidc_identity",
        }
    }
    pub(super) fn flow(self) -> &'static str {
        match self {
            #[cfg(feature = "github")]
            Self::Github => "nuages_github_flow",
            #[cfg(any(feature = "google", feature = "microsoft"))]
            Self::Oidc => "nuages_oidc_flow",
        }
    }
    pub(super) fn read(self, row: &db::Row) -> Result<Key> {
        match self {
            #[cfg(feature = "github")]
            Self::Github => Ok(Key::Number(row.try_get("subject_id")?)),
            #[cfg(any(feature = "google", feature = "microsoft"))]
            Self::Oidc => {
                let value: Vec<u8> = row.try_get("subject_id")?;
                Ok(Key::Pair(value.try_into().map_err(|_| Error::Storage)?))
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Key {
    #[cfg(feature = "github")]
    Number(i64),
    #[cfg(any(feature = "google", feature = "microsoft"))]
    Pair([u8; 32]),
}

impl Subject {
    pub(super) fn key(self) -> Result<Key> {
        Ok(match self {
            #[cfg(feature = "github")]
            Self::Github(id) => Key::Number(id),
            // The digest covers a structured tuple with exact, case-sensitive
            // subject bytes. Neither the login label nor e-mail is an ID.
            #[cfg(any(feature = "google", feature = "microsoft"))]
            Self::Oidc { issuer, sub } => Key::Pair(digest(
                "oidc-identity",
                &serde_json::to_string(&(issuer, sub))?,
            )),
        })
    }
}

impl Key {
    pub(super) fn bind(self, query: db::Statement) -> db::Statement {
        match self {
            #[cfg(feature = "github")]
            Self::Number(id) => query.bind(id),
            #[cfg(any(feature = "google", feature = "microsoft"))]
            Self::Pair(pair) => query.bind(pair.as_slice()),
        }
    }
}
