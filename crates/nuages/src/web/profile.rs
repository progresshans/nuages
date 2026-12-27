//! Present the current account without changing the authentication protocol.
//! An app can keep additional profile data behind its own authorized route.
use super::{Catalog, Context, Endpoint, Format};
use crate::{App, Error, ObjectId, Result};
use axum::http::Method;
use serde::Serialize;
use std::borrow::Cow;

/// The public identifier and username used by the request, with optional
/// presentation chosen by this app. This is not an authorization decision.
#[derive(Serialize)]
pub struct AccountDisplay<'a> {
    pub id: ObjectId,
    pub username: &'a str,
    pub display_name: Cow<'a, str>,
    pub profile_url: Option<&'a str>,
}

type DisplayName = dyn Fn(ObjectId, &str) -> String + Send + Sync;

#[derive(Default)]
pub(crate) struct Profile {
    label: Option<Box<DisplayName>>,
    route: Option<&'static str>,
    url: Option<String>,
}

impl App {
    /// Choose a plain text label for the signed-in account. The formatter
    /// receives only the public key and username. No per-page database lookup.
    #[track_caller]
    pub fn account_display(
        mut self,
        display: impl Fn(ObjectId, &str) -> String + Send + Sync + 'static,
    ) -> Self {
        self.registry.requires_accounts = true;
        if self
            .registry
            .profile
            .label
            .replace(Box::new(display))
            .is_some()
        {
            self.reject(
                Error::Schema("duplicate account display".into()),
                crate::Check::error(
                    "nuages.profile.display",
                    "Duplicate account display.",
                    "Register one account display function.",
                ),
            );
        }
        self
    }

    /// Link the current account to a protected, parameter-free HTML GET route.
    /// The destination uses its authenticated actor instead of a supplied key.
    #[track_caller]
    pub fn profile_route(mut self, route: &'static str) -> Self {
        self.registry.requires_accounts = true;
        if self.registry.profile.route.replace(route).is_some() {
            self.reject(
                Error::Schema("duplicate account profile route".into()),
                crate::Check::error(
                    "nuages.profile.route",
                    "Duplicate profile route.",
                    "Select one account profile route.",
                )
                .subject(route),
            );
        }
        self
    }
}

impl Profile {
    pub(crate) fn resolve(&mut self, catalog: &Catalog, routes: &[Endpoint]) -> Result<()> {
        let Some(name) = self.route else {
            return Ok(());
        };
        let bad = || {
            Error::Schema(format!(
                "{name}: profile_route needs a protected HTML GET without required parameters"
            ))
        };
        if !routes.iter().any(|route| {
            route.name == name
                && route.method == Method::GET
                && route.format == Format::Html
                && route.service().is_some_and(|service| !service.public)
        }) {
            return Err(bad());
        }
        self.url = Some(catalog.path(name, &[]).map_err(|_| bad())?);
        Ok(())
    }
}

impl Context {
    /// Public account display for the current actor. Anonymous requests
    /// return None. Authentication and session payloads remain unchanged.
    pub fn account_display(&self) -> Option<AccountDisplay<'_>> {
        let actor = self.actor()?;
        let id = actor.public_id();
        let username = actor.username.as_str();
        let profile = &self.state.profile;
        let display_name = profile
            .label
            .as_ref()
            .map(|label| label(id, username))
            .filter(|label| !label.trim().is_empty())
            .map(Cow::Owned)
            .unwrap_or(Cow::Borrowed(username));
        Some(AccountDisplay {
            id,
            username,
            display_name,
            profile_url: profile.url.as_deref(),
        })
    }
}
