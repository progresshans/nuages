//! Application-owned endpoints share the app's session, CSRF, routing,
//! request limits and API description. Resource views remain the default
//! when the result comes from a single model.
use crate::{
    Context, Error, Response, Result,
    app::Registry,
    spec::{Fields, Operation},
    web::{BodyKind, Endpoint, Format, Handler},
};
mod params;
pub use params::QueryParam;
pub(crate) use params::{PathKind, QueryKind};

use axum::http::Method;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::sync::Arc;

/// Returns an OpenAPI 3.1 schema at application assembly, never per request.
pub type SchemaFn = fn() -> Value;

#[derive(Clone, Copy)]
pub(crate) enum Output {
    Json(SchemaFn),
    List(Fields),
    Html,
    #[cfg(feature = "images")]
    Image,
}

pub(crate) struct Contract {
    pub public: bool,
    pub query: Vec<QueryParam>,
    path: Vec<(&'static str, PathKind)>,
    pub input: Option<SchemaFn>,
    pub output: Output,
    pub paged: bool,
    pub created: bool,
}

/// Application service view. All services require a session by default.
/// Opt into anonymous reads with [`Route::public`]. Dynamic parameters are
/// positive integer keys unless explicitly declared otherwise. Your handler
/// remains responsible for authorizing the selected objects.
pub struct Route<V = Context> {
    name: String,
    path: String,
    body: BodyKind,
    handler: Handler<V>,
    contract: Contract,
}

impl<V: 'static> Route<V> {
    fn view<F, Fut>(name: &str, path: &str, input: Option<SchemaFn>, output: Output, f: F) -> Self
    where
        F: Fn(V) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self {
            name: name.into(),
            path: path.into(),
            body: if input.is_some() {
                BodyKind::Json
            } else {
                BodyKind::Empty
            },
            handler: Arc::new(move |ctx| Box::pin(f(ctx))),
            contract: Contract {
                public: false,
                query: vec![],
                path: vec![],
                input,
                output,
                paged: false,
                created: false,
            },
        }
    }
    /// Allow anonymous GET and HEAD requests. Never relaxes a write route.
    pub fn public(mut self) -> Self {
        self.contract.public = true;
        self
    }

    /// Match a lowercase, hyphenated UUID. The same spelling is required
    /// for named links. Read the typed key with [`Context::path_uuid`].
    pub fn uuid(mut self, name: &'static str) -> Self {
        self.contract.path.push((name, PathKind::Uuid));
        self
    }

    /// Match one nonempty ASCII slug of letters, digits, '_' and '-'.
    pub fn slug(mut self, name: &'static str) -> Self {
        self.contract.path.push((name, PathKind::Slug));
        self
    }

    /// Match one decoded UTF-8 path segment, excluding dot segments,
    /// path separators and control characters.
    pub fn segment(mut self, name: &'static str) -> Self {
        self.contract.path.push((name, PathKind::Segment));
        self
    }

    /// Declare a query field. `.query("q")` is optional, single-valued text.
    pub fn query(mut self, param: impl Into<QueryParam>) -> Self {
        self.contract.query.push(param.into());
        self
    }

    /// Expose the page parameter in the route's query and OpenAPI.
    pub fn paged(mut self) -> Self {
        self.contract.paged = true;
        self
    }

    pub(crate) fn bind(
        self,
        registry: &mut Registry,
        view: impl Fn(Context) -> V + Send + Sync + 'static,
    ) -> Result<()> {
        let write = self.contract.input.is_some();
        if (self.contract.created && !write)
            || (self.contract.paged && write)
            || !self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(Error::Schema(format!(
                "invalid service route {}",
                self.name
            )));
        }
        #[cfg(feature = "images")]
        if !write && self.body == BodyKind::CommandImage {
            return Err(Error::Schema(
                "an image upload requires a POST endpoint".into(),
            ));
        }
        if self.contract.public && write {
            return Err(Error::Schema(format!(
                "{}: only GET routes may be public",
                self.name
            )));
        }
        self.contract.validate_params(&self.path)?;
        let format = if matches!(self.contract.output, Output::Html) {
            Format::Html
        } else {
            Format::Api
        };
        registry.endpoints.push(Endpoint {
            path: self.path,
            name: self.name,
            resource_key: None,
            format,
            method: if write { Method::POST } else { Method::GET },
            body: self.body,
            spec: Some(Operation::Service(Arc::new(self.contract))),
            handler: Arc::new(move |ctx| (self.handler)(view(ctx))),
        });
        Ok(())
    }
}

impl<M: crate::Policy<Site>, Site: 'static> Route<crate::ListView<M, Site>> {
    /// Describe a paginated JSON view using its mounted resource's projection.
    pub fn list<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(crate::ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, None, Output::List(Fields(M::FIELDS, None)), f).paged()
    }
    /// Bind an HTML guide to the same policy and projection as a JSON list.
    pub fn list_page<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(crate::ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, None, Output::Html, f).paged()
    }

    pub(crate) fn projection(&mut self, projection: Option<&'static [&'static str]>) {
        if let Output::List(fields) = &mut self.contract.output {
            fields.1 = projection;
        }
    }
}

impl Route {
    pub fn get<F, Fut>(name: &str, path: &str, output: SchemaFn, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, None, Output::Json(output), f)
    }
    /// Register an HTML GET page. API-only apps omit this route entirely.
    pub fn page<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, None, Output::Html, f)
    }

    pub fn post<F, Fut>(name: &str, path: &str, input: SchemaFn, output: SchemaFn, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, Some(input), Output::Json(output), f)
    }
    /// The first delivery can return 201 while an idempotent replay uses 200.
    pub fn created(mut self) -> Self {
        self.contract.created = true;
        self
    }
    /// Require a multipart file and a JSON object in the "data" part.
    #[cfg(feature = "images")]
    pub fn with_image(mut self) -> Self {
        self.body = BodyKind::CommandImage;
        self
    }
    #[cfg(feature = "images")]
    pub fn image<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, None, Output::Image, f)
    }
}

impl Context {
    /// Read a declared service parameter, e.g. `ctx.query::<&str>("q")?`.
    /// Repeated fields deserialize as a list. A missing optional key is None.
    pub fn query<'a, T: serde::Deserialize<'a>>(&'a self, name: &str) -> Result<Option<T>> {
        self.query
            .get(name)
            .map(|value| T::deserialize(value).map_err(|_| Error::Invalid("query type")))
            .transpose()
    }

    /// Consume a parsed JSON object without reading the body again.
    pub fn input<T: DeserializeOwned>(&mut self) -> Result<T> {
        crate::input::typed(std::mem::take(&mut self.data))
    }
    /// Take the parsed request object without deserializing it a second
    /// time. This preserves arbitrary document keys and numeric precision.
    pub fn input_document(&mut self) -> Result<crate::JsonDocument> {
        crate::JsonDocument::from_value(Value::Object(std::mem::take(&mut self.data)))
    }
    pub fn path_key<M>(&self, name: &str) -> Result<crate::data::Key<M>> {
        self.param(name)?.parse().map_err(|_| Error::NotFound)
    }

    /// Read a typed UUID key from a [`Route::uuid`] parameter.
    pub fn path_uuid<M>(&self, name: &str) -> Result<crate::data::UuidKey<M>> {
        self.param(name)?.parse().map_err(|_| Error::NotFound)
    }
}

#[cfg(feature = "images")]
impl Response {
    pub fn image(bytes: Vec<u8>, mime: &str) -> Result<Self> {
        let content_type = match mime {
            "image/png" => "image/png",
            "image/jpeg" => "image/jpeg",
            _ => return Err(Error::UnsupportedMedia),
        };
        Ok(Self::bytes(bytes, content_type))
    }
}
