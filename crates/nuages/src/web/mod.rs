mod account;
pub(crate) use account::register_accounts;
mod dispatch;
pub(crate) use dispatch::request_id;
pub(crate) mod response;
mod routes;
#[cfg(feature = "images")]
mod upload;

use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

use crate::{
    Error, Result,
    app::Runtime,
    auth::{Actor, Auth, Session},
    data::Model,
    input::{self, Fields},
};
pub use response::Response;
pub(crate) use routes::{BodyKind, Endpoint, Format, router, valid_base};

/// Context handed to an application view. The raw SQL pool and request body
/// are private. A view can only select one of the registered resources.
pub struct Context {
    pub(crate) state: Arc<Runtime>,
    pub(crate) params: BTreeMap<String, String>,
    pub(crate) session: Option<Session>,
    pub(crate) query: Fields,
    pub(crate) data: Fields,
    pub(crate) path: String,
    pub(crate) id: String,
    pub(crate) form: bool,
    pub(crate) read_only: bool,
    pub(crate) ko: bool,
    #[cfg(feature = "images")]
    pub(crate) upload: Option<tempfile::NamedTempFile>,
}

impl Context {
    pub fn actor(&self) -> Option<&Actor> {
        self.session.as_ref().and_then(Session::actor)
    }
    pub fn require_user(&self) -> Result<&Actor> {
        self.actor().ok_or(Error::LoginRequired)
    }
    pub fn request_id(&self) -> &str {
        &self.id
    }
    pub fn language(&self) -> &'static str {
        if self.ko { "ko" } else { "en" }
    }
    pub fn param(&self, name: &str) -> Result<&str> {
        self.params
            .get(name)
            .map(String::as_str)
            .ok_or(Error::NotFound)
    }
    pub fn page(&self) -> Result<u32> {
        match self.query.get("page") {
            Some(Value::String(s)) => {
                u32::try_from(input::positive_int(s)?).map_err(|_| Error::Invalid("page"))
            }
            Some(_) => Err(Error::Invalid("page")),
            None => Ok(1),
        }
    }
    pub fn json<T: Serialize>(&self, value: T) -> Result<Response> {
        Response::json(200, value)
    }
    pub fn url_for(&self, name: &str, parameters: &[(&str, &str)]) -> Result<String> {
        self.state.catalog.path(name, parameters)
    }
    pub(crate) fn auth(&self) -> Result<&Auth> {
        self.state.auth.as_ref().ok_or(Error::NotFound)
    }
    pub(crate) fn session(&self) -> Result<&Session> {
        self.session.as_ref().ok_or(Error::LoginRequired)
    }
    pub(crate) fn key<M: Model>(&self) -> Result<crate::data::Key<M>> {
        self.param("id")?.parse().map_err(|_| Error::NotFound)
    }

    /// Reuse the authenticated identity and local URLs across every partial.
    pub(crate) fn base(&self) -> Value {
        let url = |name: &str| self.url_for(name, &[]).ok();
        let lang = |code| self.language_url(code, None);
        json!({
            "lang":self.language(),"site":self.state.title,"generic":true,
            "user":self.actor(),"csrf":self.session.as_ref().map(Session::csrf),
            "urls":{"css":url("nuages_css"),"list":self.state.home,"login":url("page_login"),
              "signup":url("page_signup"),"logout":url("page_logout"),"reset":url("page_reset"),
              "ko":lang("ko"),"en":lang("en")},
            "request_id":self.id,
        })
    }

    fn language_url(&self, code: &str, flag: Option<&str>) -> String {
        let params = self
            .query
            .iter()
            .filter(|(k, _)| matches!(k.as_str(), "q" | "page") || Some(k.as_str()) == flag)
            .map(|(k, v)| (k.as_str(), v.as_str().unwrap_or("")))
            .chain([("lang", code)]);
        format!("{}?{}", self.path, encode(params))
    }

    pub(crate) fn list_language_links(&self, layout: &mut Value, flag: &str) {
        for lang in ["ko", "en"] {
            layout["urls"][lang] = self.language_url(lang, Some(flag)).into();
        }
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
