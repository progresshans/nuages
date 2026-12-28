mod account;
pub(crate) use account::register_accounts;
mod conditional;
mod cors;
pub(crate) use cors::Cors;
mod dispatch;
#[cfg(feature = "i18n")]
pub(crate) use dispatch::korean;
pub(crate) use dispatch::request_id;
mod middleware;
pub use middleware::{Middleware, RequestInfo, ResponseHeaders};
#[cfg(any(feature = "images", feature = "files"))]
pub(crate) mod multipart;
mod profile;
pub use profile::AccountDisplay;
pub(crate) use profile::Profile;
mod rate;
pub(crate) mod response;
mod routes;
#[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
mod social;
#[cfg(feature = "images")]
mod upload;

use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

use crate::{
    Error, Result,
    app::Runtime,
    auth::{Actor, Auth, Session, TokenAccess},
    data::Model,
    input::{self, Fields},
};
pub use response::Response;
pub(crate) use routes::{BodyKind, Catalog, Endpoint, Format, Handler, router, valid_base};

// Only a response constructed from registered, versioned public bytes can
// opt out of the normal private cache policy.
#[derive(Clone)]
pub(crate) struct VersionedAsset;

#[derive(Clone)]
pub(crate) enum Credential {
    Session(Session),
    Token(TokenAccess),
}

/// Navigation for a numbered page, preserving only explicitly supplied parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PageLinks {
    pub prev: Option<String>,
    pub next: Option<String>,
}

/// Context handed to an application view. The raw SQL pool and request body
/// are private. A view can only select one of the registered resources.
pub struct Context {
    endpoint: Arc<Endpoint>,
    method: axum::http::Method,
    pub(crate) state: Arc<Runtime>,
    pub(crate) params: BTreeMap<String, String>,
    pub(crate) credential: Option<Credential>,
    pub(crate) query: Fields,
    pub(crate) data: Fields,
    // Set only after a guest form has passed validation, never serialized.
    pub(crate) guest_submission: Option<[u8; 32]>,
    pub(crate) path: String,
    pub(crate) id: String,
    data_scope: middleware::RequestData,
    headers: middleware::RequestHeaders,
    pub(crate) form: bool,
    pub(crate) read_only: bool,
    pub(crate) ko: bool,
    pub(crate) language: &'static str,
    #[cfg(feature = "images")]
    pub(crate) upload: Option<tempfile::NamedTempFile>,
    #[cfg(feature = "files")]
    pub(crate) files: Option<crate::attachments::Uploads>,
}

impl Context {
    /// Read a public, singleton request header declared with [crate::Route::header].
    /// Names are case-insensitive. Undeclared and absent headers return None.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }

    pub(crate) fn input_schema(&self) -> Option<&Value> {
        Some(self.endpoint.service()?.input.as_ref()?.document())
    }

    pub fn actor(&self) -> Option<&Actor> {
        match self.credential.as_ref()? {
            Credential::Session(session) => session.actor(),
            Credential::Token(access) => Some(&access.actor),
        }
    }
    pub fn require_user(&self) -> Result<&Actor> {
        self.actor().ok_or(Error::LoginRequired)
    }
    /// The request's HTTP verb, including HEAD when routed to a GET view.
    pub fn method(&self) -> &str {
        self.method.as_str()
    }
    /// The canonical route name. Generated routes include their resource
    /// namespace, even when a short URL alias is available.
    pub fn route_name(&self) -> &str {
        &self.endpoint.name
    }
    /// Safe to use as a metric label. Values from the URL are not substituted.
    pub fn route_pattern(&self) -> &str {
        &self.endpoint.path
    }
    pub fn request_id(&self) -> &str {
        &self.id
    }
    /// Read this request's typed middleware value. Repeated reads borrow
    /// the same value. No other request or application state is consulted.
    pub fn request_data<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.data_scope.get()
    }
    pub fn language(&self) -> &'static str {
        self.language
    }
    pub fn param(&self, name: &str) -> Result<&str> {
        self.params
            .get(name)
            .map(String::as_str)
            .ok_or(Error::NotFound)
    }
    pub fn page(&self) -> Result<u32> {
        input::page(&self.query)
    }
    pub fn json<T: Serialize>(&self, value: T) -> Result<Response> {
        Response::json(200, value)
    }
    pub fn url_for(&self, name: &str, parameters: &[(&str, &str)]) -> Result<String> {
        self.state.catalog.path(name, parameters)
    }
    /// A local URL for a registered asset, e.g. "agenda/icons/door.svg".
    pub fn asset_url(&self, name: &str) -> Result<String> {
        self.state.asset_url(name)
    }
    /// Reverse a named service or generated list using decoded arguments.
    /// The destination validates parameter names, types and multiplicity.
    /// Building a link does not grant access to its results.
    pub fn url_for_query(
        &self,
        name: &str,
        path: &[(&str, &str)],
        query: &[(&str, &str)],
    ) -> Result<String> {
        self.state.catalog.link(name, path, query)
    }
    /// Build a numbered link with the same validation and encoding as url_for_query.
    /// The caller supplies the filters to retain, without a page key.
    pub fn page_url(
        &self,
        number: u32,
        name: &str,
        path: &[(&str, &str)],
        query: &[(&str, &str)],
    ) -> Result<String> {
        if number == 0 || query.iter().any(|(key, _)| *key == "page") {
            return Err(Error::Invalid("page"));
        }
        let text = number.to_string();
        let mut pairs = Vec::with_capacity(query.len() + 1);
        pairs.extend_from_slice(query);
        pairs.push(("page", &text));
        self.url_for_query(name, path, &pairs)
    }

    /// Link the adjacent pages without a count query or forwarding arbitrary input.
    pub fn page_links<T>(
        &self,
        page: &crate::data::Page<T>,
        name: &str,
        path: &[(&str, &str)],
        query: &[(&str, &str)],
    ) -> Result<PageLinks> {
        if page.page == 0 || query.iter().any(|(key, _)| *key == "page") {
            return Err(Error::Invalid("page"));
        }
        let link = |n| self.page_url(n, name, path, query);
        Ok(PageLinks {
            prev: page.previous_number().map(link).transpose()?,
            next: page.next_number().map(link).transpose()?,
        })
    }

    /// Render a registered HTML template using the app layout and escaped
    /// page data under `page`. User data never replaces the session or links.
    pub fn template(&self, name: &'static str, data: impl Serialize) -> Result<Response> {
        // Only a service template sees the full, declared query. Built-in
        // forms keep a narrow allowlist (never forward account reset tokens).
        let mut base = self.layout(|_| true);
        base["page"] = serde_json::to_value(data)?;
        self.render(name, base, 200)
    }

    pub(crate) fn auth(&self) -> Result<&Auth> {
        self.state.auth.as_ref().ok_or(Error::NotFound)
    }
    pub(crate) fn session(&self) -> Result<&Session> {
        match &self.credential {
            Some(Credential::Session(session)) => Ok(session),
            _ => Err(Error::LoginRequired),
        }
    }
    pub(crate) fn key<M: Model>(&self) -> Result<M::Id> {
        self.param("id")?.parse().map_err(|_| Error::NotFound)
    }

    /// Reuse the authenticated identity and local URLs across every partial.
    pub(crate) fn base(&self) -> Value {
        self.layout(|key| matches!(key, "q" | "page"))
    }

    fn layout(&self, keep: impl Fn(&str) -> bool) -> Value {
        let url = |name: &str| self.url_for(name, &[]).ok();
        let layout = json!({
            "lang":if self.ko {"ko"}else{"en"},"locale":self.language(),"site":self.state.title,"generic":true,
            "user":self.account_display(),"csrf":self.session().ok().map(Session::csrf),
            "urls":{"admin_home": self.admin_home(), "css":url("nuages_css"),"home":self.state.home,"list":self.state.home,"login":url("page_login"),
              "signup":url("page_signup"),"logout":url("page_logout"),"reset":url("page_reset"),
              "email_change": url("page_email_change"),
              },
            "request_id":self.id,
        });
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        let layout = social::layout(self, layout);
        let mut layout = layout;
        #[cfg(feature = "i18n")]
        if let Some(scope) = &self.endpoint.translation_scope {
            layout["translation_scope"] = scope.name.into();
        }
        self.language_links(&mut layout, keep);
        layout
    }

    fn language_url(&self, code: &str, keep: impl Fn(&str) -> bool) -> String {
        let mut query = form_urlencoded::Serializer::new(String::new());
        for (key, value) in &self.query {
            if !keep(key) {
                continue;
            }
            let parts = match value {
                Value::Array(values) => values.as_slice(),
                _ => std::slice::from_ref(value),
            };
            for part in parts {
                match part {
                    Value::String(s) => query.append_pair(key, s),
                    Value::Number(_) | Value::Bool(_) => query.append_pair(key, &part.to_string()),
                    _ => continue,
                };
            }
        }
        query.append_pair("lang", code);
        format!("{}?{}", self.path, query.finish())
    }

    pub(crate) fn language_links(&self, layout: &mut Value, keep: impl Fn(&str) -> bool) {
        for lang in ["ko", "en"] {
            layout["urls"][lang] = self.language_url(lang, &keep).into();
        }
        #[cfg(feature = "i18n")]
        {
            layout["languages"]=Value::Array(self.state.locales.labels().map(|(tag,label)|{
                json!({"tag":tag,"label":label,"url":self.language_url(tag,&keep),"selected":self.language()==tag})
            }).collect());
        }
    }

    /// Only called after validating this list's query. Receipt identifiers
    /// belong to a single action result, not to the chosen list criteria.
    pub(crate) fn list_language_links(&self, layout: &mut Value, admin: bool) {
        self.language_links(layout, |key| !admin || key != "result");
    }

    pub(crate) fn render(&self, name: &str, view: Value, status: u16) -> Result<Response> {
        self.state.render(name, &view, status)
    }
}

pub(crate) fn encode<'a>(iter: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(iter)
        .finish()
}
