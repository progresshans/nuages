//! Provider selection is fixed by the route, never by a query parameter,
//! a submitted issuer or credentials from the browser.
use super::{Accounts, Error, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    #[cfg(feature = "github")]
    Github,
    #[cfg(feature = "google")]
    Google,
    #[cfg(feature = "microsoft")]
    Microsoft,
}

// Static strings serve the router, audit log and API together. Provider
// identity, callback and transient proof domains cannot drift independently.
pub(super) struct Names {
    pub slug: &'static str,
    pub label: &'static str,
    pub template: &'static str,
    pub login_prefix: &'static str,
    pub callback: &'static str,
    pub page: &'static str,
    pub pending: &'static str,
    pub site: &'static str,
    pub session: &'static str,
    pub state: &'static str,
    pub start: &'static str,
    pub login: &'static str,
    pub linked: &'static str,
    pub unlinked: &'static str,
    pub denied: &'static str,
    pub mfa: &'static str,
    pub parameters: &'static [&'static str],
}

macro_rules! names {
    ($slug:literal,$label:literal,$prefix:literal $(,$param:literal)*) => {
        &Names {
            slug:$slug, label:$label, login_prefix:$prefix,
            template:concat!($slug,".html"),
            callback:concat!("/auth/",$slug,"/callback/"),
            page:concat!("/auth/",$slug,"/confirm/"),
            pending:concat!("/api/auth/",$slug,"/pending/"),
            site:concat!($slug,"-site"),session:concat!($slug,"-session"),
            state:concat!($slug,"-state"),start:concat!($slug,"-start"),
            login:concat!($slug,".login"),linked:concat!($slug,".linked"),
            unlinked:concat!($slug,".unlinked"),denied:concat!($slug,"_denied"),
            mfa:concat!($slug,"_local_mfa"),
            parameters:&["state","code","error","error_description","error_uri","iss" $(,$param)*],
        }
    };
}

impl Kind {
    pub(super) const fn names(self) -> &'static Names {
        match self {
            #[cfg(feature = "github")]
            Self::Github => names!("github", "GitHub", "@"),
            #[cfg(feature = "google")]
            Self::Google => names!("google", "Google", "", "scope", "authuser", "prompt", "hd"),
            #[cfg(feature = "microsoft")]
            Self::Microsoft => names!(
                "microsoft",
                "Microsoft",
                "",
                "session_state",
                "client_info",
                "error_codes",
                "correlation_id",
                "trace_id",
                "timestamp"
            ),
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        self.names().slug
    }
    pub(crate) fn label(self) -> &'static str {
        self.names().label
    }
    pub(crate) const fn callback(self) -> &'static str {
        self.names().callback
    }
    pub(crate) fn template(self) -> &'static str {
        self.names().template
    }
    pub(crate) fn login_prefix(self) -> &'static str {
        self.names().login_prefix
    }
    pub(crate) fn parameters(self) -> &'static [&'static str] {
        self.names().parameters
    }
    pub(crate) fn accepts_parameter(self, name: &str) -> bool {
        self.parameters().contains(&name)
    }
    pub(crate) fn denied(self) -> Error {
        Error::field("", self.names().denied)
    }
}

#[derive(Clone)]
pub(in crate::auth) struct Provider {
    pub(in crate::auth) kind: Kind,
    pub(in crate::auth) client_id: String,
    pub(in crate::auth) secret: String,
    #[cfg(feature = "microsoft")]
    pub(super) tenant: Option<String>,
    #[cfg(any(feature = "google", feature = "microsoft"))]
    pub(super) keys: super::oidc::KeyCache,
    #[cfg(test)]
    pub(in crate::auth) local: Option<String>,
}

#[derive(Clone, Default)]
pub(in crate::auth) struct Settings {
    providers: Vec<Provider>,
    signup: Option<crate::Form>,
    returns: Vec<(Kind, String)>,
}

impl Settings {
    // Both the tenant and the credentials are builder options. Specifying
    // them in either order must preserve the directory restriction.
    fn registration(&mut self, kind: Kind) -> &mut Provider {
        let next = self.providers.len();
        let at = self
            .providers
            .iter()
            .position(|p| p.kind == kind)
            .unwrap_or(next);
        if at == next {
            self.providers.push(Provider {
                kind,
                client_id: String::new(),
                secret: String::new(),
                #[cfg(feature = "microsoft")]
                tenant: None,
                #[cfg(any(feature = "google", feature = "microsoft"))]
                keys: Default::default(),
                #[cfg(test)]
                local: None,
            });
        }
        &mut self.providers[at]
    }
}

impl Accounts {
    /// Let an unrecognized provider identity start a passwordless account.
    /// Local password signup remains a separate opt-in. No user is created
    /// until the original browser explicitly confirms the proposed account.
    #[must_use]
    pub fn social_signup(mut self) -> Self {
        self.social.signup.get_or_insert_with(crate::Form::new);
        self
    }

    /// Enable social signup with additional admission checks such as an
    /// invitation or required consent. Inputs are validated, never persisted
    /// as account attributes or passed to the identity provider.
    #[must_use]
    pub fn social_signup_form(mut self, form: crate::Form) -> Self {
        self.social.signup = Some(form);
        self
    }

    pub(crate) fn allows_social_signup(&self) -> bool {
        self.social.signup.is_some()
    }

    pub(crate) fn social_form(&self) -> Option<&crate::Form> {
        self.social.signup.as_ref()
    }

    /// Connect a Google web OAuth client using a fixed OpenID Connect callback
    /// at /auth/google/callback/. Existing accounts must explicitly opt in.
    #[cfg(feature = "google")]
    #[must_use]
    pub fn google(self, client_id: impl Into<String>, client_secret: impl Into<String>) -> Self {
        self.with_provider(Kind::Google, client_id.into(), client_secret.into())
    }

    #[cfg(feature = "google")]
    pub fn google_enabled(&self) -> bool {
        self.provider(Kind::Google).is_some()
    }

    /// Same-origin page to resume a Google authorization. A pending proof
    /// must still be confirmed by a separate POST.
    #[cfg(feature = "google")]
    #[must_use]
    pub fn google_return_path(self, path: impl Into<String>) -> Self {
        self.with_social_return(Kind::Google, path.into())
    }

    /// Register an Entra v2 web client. By default both personal and work
    /// accounts are eligible, subject to the application's registration.
    #[cfg(feature = "microsoft")]
    #[must_use]
    pub fn microsoft(self, client_id: impl Into<String>, client_secret: impl Into<String>) -> Self {
        self.with_provider(Kind::Microsoft, client_id.into(), client_secret.into())
    }

    /// Require one Microsoft directory, identified by its tenant GUID.
    /// This also restricts the expected token issuer and signing keys.
    #[cfg(feature = "microsoft")]
    #[must_use]
    pub fn microsoft_tenant(mut self, tenant: impl Into<String>) -> Self {
        self.social.registration(Kind::Microsoft).tenant = Some(tenant.into().to_ascii_lowercase());
        self
    }

    /// Fixed same-origin page for the Microsoft confirmation step.
    #[cfg(feature = "microsoft")]
    #[must_use]
    pub fn microsoft_return_path(self, path: impl Into<String>) -> Self {
        self.with_social_return(Kind::Microsoft, path.into())
    }

    #[cfg(feature = "microsoft")]
    pub fn microsoft_enabled(&self) -> bool {
        self.provider(Kind::Microsoft).is_some()
    }

    #[cfg(any(feature = "google", feature = "microsoft"))]
    pub(crate) fn oidc_enabled(&self) -> bool {
        self.social_providers()
            .any(|k| matches!(k.storage(), super::storage::Storage::Oidc))
    }

    pub(in crate::auth) fn provider(&self, kind: Kind) -> Option<&Provider> {
        self.social.providers.iter().find(|p| p.kind == kind)
    }

    pub(crate) fn social_providers(&self) -> impl Iterator<Item = Kind> + '_ {
        self.social.providers.iter().map(|p| p.kind)
    }

    pub(in crate::auth) fn with_provider(
        mut self,
        kind: Kind,
        client_id: String,
        secret: String,
    ) -> Self {
        let registration = self.social.registration(kind);
        registration.client_id = client_id;
        registration.secret = secret;
        self
    }

    pub(in crate::auth) fn with_social_return(mut self, kind: Kind, path: String) -> Self {
        self.social.returns.retain(|(k, _)| *k != kind);
        self.social.returns.push((kind, path));
        self
    }

    pub(crate) fn social_destination(&self, kind: Kind) -> &str {
        self.social
            .returns
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, path)| path.as_str())
            .unwrap_or(if self.headless {
                kind.names().pending
            } else {
                kind.names().page
            })
    }

    pub(in crate::auth) fn validate_social(&self) -> Result<()> {
        if let Some(form) = self.social_form() {
            if self.social.providers.is_empty() {
                return Err(Error::Schema("social signup requires a provider".into()));
            }
            if self.email_login() && !self.verification_enabled() {
                return Err(Error::Schema("social signup with email login requires a mailbox and HTML or verification_url".into()));
            }
            form.validate(&[])?;
            for field in [
                "action",
                "ticket",
                "username",
                "email",
                "password",
                "password_confirm",
                "recovery_key",
                "token",
                "staff",
                "is_staff",
                "groups",
                "permissions",
                "auth_version",
            ] {
                if form.accepts(field) {
                    return Err(Error::Schema(format!(
                        "reserved social signup input {field}"
                    )));
                }
            }
        }
        for provider in &self.social.providers {
            #[cfg(feature = "microsoft")]
            if let Some(id) = provider.tenant.as_deref()
                && !super::oidc::valid_tenant(id)
            {
                return Err(Error::Schema("expected a Microsoft tenant GUID".into()));
            }
            if [&provider.client_id, &provider.secret]
                .into_iter()
                .any(|s| {
                    s.is_empty()
                        || !s.bytes().all(|c| c.is_ascii_graphic())
                        || (provider.kind.slug() == "github" && s.len() > 256)
                })
            {
                return Err(Error::Schema(format!(
                    "invalid {} OAuth app credentials",
                    provider.kind.label()
                )));
            }
        }
        for (kind, path) in &self.social.returns {
            if self.provider(*kind).is_none()
                || !path.starts_with('/')
                || path.contains("//")
                || self.social_providers().any(|p| path == p.callback())
                || path.len() > 1024
                || !path
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_'))
            {
                return Err(Error::Schema(format!(
                    "expected a fixed local {} return path",
                    kind.label()
                )));
            }
        }
        Ok(())
    }

    #[cfg(all(test, feature = "sqlite"))]
    pub(crate) fn social_test_origin(mut self, kind: Kind, base: String) -> Self {
        let mut matches = self.social.providers.iter_mut().filter(|p| p.kind == kind);
        matches.next().expect("registered test provider").local = Some(base);
        self
    }
}
