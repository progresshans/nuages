//! Arguments shared by named links, inbound service views and the API description.
use super::Contract;
use crate::{
    Error, Result,
    data::{Kind, Model, Store},
    input,
};
use serde_json::Value;
use std::collections::BTreeSet;

/// A single, public, text request header, shared with the route's middleware.
/// This is not a credential source. Do not declare sensitive custom headers.
#[derive(Clone, Copy, Debug)]
pub struct HeaderParam {
    pub(crate) name: &'static str,
    pub(crate) required: bool,
    pub(crate) max_len: Option<usize>,
}

impl From<&'static str> for HeaderParam {
    fn from(name: &'static str) -> Self {
        Self::text(name)
    }
}

impl HeaderParam {
    pub const fn text(name: &'static str) -> Self {
        Self {
            name,
            required: false,
            max_len: None,
        }
    }
    /// Require presence. As with query text, an empty value is present.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }
    /// Bound the printable ASCII value in bytes, before copying it.
    #[must_use]
    pub const fn max_len(mut self, limit: usize) -> Self {
        self.max_len = Some(limit);
        self
    }
}

fn reserved_header(name: &str) -> bool {
    matches!(
        name,
        "*" | "accept"
            | "host"
            | "origin"
            | "referer"
            | "connection"
            | "forwarded"
            | "keep-alive"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "expect"
            | "via"
            | "x-real-ip"
            | "x-request-id"
            | "cf-connecting-ip"
            | "true-client-ip"
    ) || [
        "content-",
        "x-forwarded-",
        "access-control-",
        "proxy-",
        "sec-",
    ]
    .iter()
    .any(|&prefix| name.starts_with(prefix))
        || name == "api-key"
        || name.ends_with("-api-key")
        || name.split('-').any(|part| {
            matches!(
                part,
                "auth"
                    | "authorization"
                    | "authentication"
                    | "token"
                    | "cookie"
                    | "cookie2"
                    | "csrf"
                    | "xsrf"
                    | "csrftoken"
                    | "xsrftoken"
                    | "password"
                    | "secret"
                    | "signature"
                    | "session"
                    | "apikey"
                    | "credential"
                    | "credentials"
            )
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathKind {
    Key,
    Uuid,
    FileId,
    Slug,
    Segment,
}

impl PathKind {
    pub(crate) fn accepts(self, s: &str) -> bool {
        match self {
            Self::Key => input::positive_int(s).is_ok(),
            Self::Uuid => s.parse::<crate::data::UuidKey<()>>().is_ok(),
            Self::FileId => {
                s.len() == 32 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
            }
            Self::Slug => input::valid_slug(s),
            Self::Segment => {
                !s.is_empty()
                    && !matches!(s, "." | "..")
                    && !s.contains(['/', '\\'])
                    && !s.chars().any(char::is_control)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum QueryKind {
    Text,
    Integer,
    Bool,
    Key(PathKind),
}

impl QueryKind {
    fn parse(self, value: &mut Value) -> Result<()> {
        let invalid = || Error::Invalid("query parameter");
        let raw = value.as_str().ok_or_else(invalid)?;
        *value = match self {
            Self::Text => return Ok(()),
            // The same wire spelling is used in URLs, OpenAPI, and the
            // typed key deserializer. Never round a large key to a number.
            Self::Key(kind) => return kind.accepts(raw).then_some(()).ok_or_else(invalid),
            Self::Integer => Value::from(raw.parse::<i64>().map_err(|_| invalid())?),
            Self::Bool => Value::Bool(raw.parse::<bool>().map_err(|_| invalid())?),
        };
        Ok(())
    }
}

/// Declare a service route's query parameter. Each parameter is optional
/// and single-valued unless explicitly marked `required` or `repeated`.
/// Pass a string to `Route::query` for a plain text parameter.
#[derive(Clone, Copy, Debug)]
pub struct QueryParam {
    pub(crate) name: &'static str,
    pub(crate) kind: QueryKind,
    pub(crate) required: bool,
    pub(crate) repeated: bool,
}

impl From<&'static str> for QueryParam {
    fn from(name: &'static str) -> Self {
        Self::text(name)
    }
}

impl QueryParam {
    pub const fn text(name: &'static str) -> Self {
        Self {
            name,
            kind: QueryKind::Text,
            required: false,
            repeated: false,
        }
    }
    /// Accept the canonical integer or UUID key of a model, as a string.
    /// With `QueryParam::key::<Product>("id").required().repeated()`, use
    /// `ctx.query::<Vec<Key<Product>>>("id")?` for an integer-keyed product.
    /// This validates only the key format. The handler still checks access.
    pub const fn key<M: Model>(name: &'static str) -> Self {
        // RecordKey is sealed to Key and UuidKey.
        let shape = match M::Id::KIND {
            Kind::UuidKey => PathKind::Uuid,
            _ => PathKind::Key,
        };
        Self {
            kind: QueryKind::Key(shape),
            ..Self::text(name)
        }
    }
    /// A signed 64-bit integer.
    pub const fn integer(name: &'static str) -> Self {
        Self {
            kind: QueryKind::Integer,
            ..Self::text(name)
        }
    }
    /// Accepts the strings `true` and `false`.
    pub const fn boolean(name: &'static str) -> Self {
        Self {
            kind: QueryKind::Bool,
            ..Self::text(name)
        }
    }
    /// Require the key. Blank text is a present value.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }
    /// Accept repeated keys, preserving their order even for a single entry.
    #[must_use]
    pub const fn repeated(mut self) -> Self {
        self.repeated = true;
        self
    }
}

impl Contract {
    pub(crate) fn validate_params(&self, path: &str) -> Result<()> {
        let mut headers = BTreeSet::new();
        for header in &self.headers {
            let name = header.name.to_ascii_lowercase();
            if axum::http::HeaderName::from_bytes(name.as_bytes()).is_err()
                || reserved_header(&name.replace('_', "-"))
                || !headers.insert(name)
            {
                return Err(Error::Schema(format!(
                    "{path}: invalid, reserved or duplicate application header"
                )));
            }
        }
        let mut seen = BTreeSet::new();
        for &(name, _) in &self.path {
            let placeholder = format!("{{{name}}}");
            if !seen.insert(name) || !path.split('/').any(|part| part == placeholder) {
                return Err(Error::Schema(format!(
                    "{path}: unknown or duplicate path parameter {name}"
                )));
            }
        }
        if let Some(count) = self.typed_keys
            && (count != seen.len()
                || count != path.split('/').filter(|s| s.starts_with('{')).count())
        {
            return Err(Error::Schema(format!(
                "{path}: declare exactly one RouteParams field per path key"
            )));
        }
        seen.clear();
        for q in &self.query {
            if matches!(q.name, "lang" | "page")
                || q.name.is_empty()
                || q.name.chars().any(char::is_control)
                || !seen.insert(q.name)
            {
                return Err(Error::Schema(format!(
                    "{path}: invalid, reserved or duplicate query parameter {}",
                    q.name
                )));
            }
        }
        Ok(())
    }
    pub(crate) fn path_kind(&self, name: &str) -> PathKind {
        self.path
            .iter()
            .find(|(key, _)| *key == name)
            .map_or(PathKind::Key, |(_, kind)| *kind)
    }
    pub(crate) fn repeated(&self, name: &str) -> bool {
        self.query.iter().any(|p| p.name == name && p.repeated)
    }
    /// The common language parameter is consumed by the dispatcher.
    pub(crate) fn bind_query(&self, values: &mut input::Fields) -> Result<()> {
        for key in values.keys() {
            if self.paged && key == "page" {
                input::page(values)?;
            } else if !self.query.iter().any(|q| q.name == key) {
                return Err(Error::Invalid("unknown query parameter"));
            }
        }
        for param in &self.query {
            let Some(value) = values.get_mut(param.name) else {
                if param.required {
                    return Err(Error::Invalid("missing query parameter"));
                }
                continue;
            };
            if param.repeated {
                for item in value.as_array_mut().ok_or(Error::Invalid("query array"))? {
                    param.kind.parse(item)?;
                }
            } else {
                param.kind.parse(value)?;
            }
        }
        Ok(())
    }
}
