//! GitHub.com returns a numeric identity via the authenticated user API.
//! Keep its installed storage and public account settings stable.
mod provider;
#[cfg(all(test, feature = "sqlite"))]
mod tests;

use super::{Accounts, social::Kind};
#[cfg(all(test, feature = "sqlite"))]
use super::{Error, Result, token};
pub(crate) const SCHEMA: &str = include_str!("schema.sql");
#[cfg(all(test, feature = "sqlite"))]
const CALLBACK: &str = Kind::Github.callback();

impl Accounts {
    /// Enable an OAuth app registered at GitHub.com. The callback is always
    /// the configured application origin followed by /auth/github/callback/.
    #[must_use]
    pub fn github(self, client_id: impl Into<String>, client_secret: impl Into<String>) -> Self {
        self.with_provider(Kind::Github, client_id.into(), client_secret.into())
    }

    /// Fixed local frontend page after the GitHub callback. The frontend
    /// reads the pending identity and submits the confirmation separately.
    #[must_use]
    pub fn github_return_path(self, path: impl Into<String>) -> Self {
        self.with_social_return(Kind::Github, path.into())
    }

    pub fn github_enabled(&self) -> bool {
        self.provider(Kind::Github).is_some()
    }
}
