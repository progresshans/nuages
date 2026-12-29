//! Application-owned endpoints share the app's session, CSRF, routing,
//! request limits and API description. Resource views remain the default
//! when the result comes from a single model.
use crate::{
    Context, Error, Response, Result,
    app::Registry,
    spec::{Fields, Operation},
    web::{BodyKind, Endpoint, Format, Handler},
};
mod body;
use body::JsonBody;
pub use body::JsonInput;
mod form_view;
pub use form_view::FormView;
mod lifecycle;
mod webhook;
pub use webhook::{Webhook, WebhookRequest};
mod named;
pub use named::{NamedRoute, RouteKey, RouteParams};
mod params;
pub use params::{HeaderParam, QueryParam};
pub(crate) use params::{PathKind, QueryKind};

use axum::http::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{sync::Arc, time::Duration};

/// Returns an OpenAPI 3.1 schema at application assembly, never per request.
pub type SchemaFn = fn() -> Value;

pub(crate) enum Output {
    Json(JsonBody),
    Empty,
    List(Fields),
    Cursor(Fields),
    Download(&'static str),
    Html,
    #[cfg(feature = "images")]
    Image,
}

// JSON service POSTs always support a 200 reply. The app may distinguish
// an initial creation or a submission for processing from a replay.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PostSuccess {
    Standard,
    Created,
    Accepted,
    Conflict,
}

pub(crate) struct Contract {
    pub method: Method,
    pub public: bool,
    /// Both POST transports of one explicit, session-backed guest form.
    pub guest: Option<&'static str>,
    pub api_token: bool,
    pub webhook: Option<Webhook>,
    pub query: Vec<QueryParam>,
    pub headers: Vec<HeaderParam>,
    path: Vec<(&'static str, PathKind)>,
    typed_keys: Option<usize>,
    pub input: Option<JsonBody>,
    pub output: Output,
    pub lifecycle: lifecycle::Lifecycle,
    pub body_limit: Option<usize>,
    pub read_timeout: Option<Duration>,
    pub rate_limit: Option<(u32, Duration)>,
    pub paged: bool,
    pub conditional: bool,
    post_success: PostSuccess,
}

impl Contract {
    fn allow(&mut self, outcome: PostSuccess) {
        self.post_success =
            if self.post_success == PostSuccess::Standard || self.post_success == outcome {
                outcome
            } else {
                PostSuccess::Conflict
            };
    }

    // Validation and OpenAPI share one status declaration.
    pub(crate) fn additional_success(&self) -> Option<StatusCode> {
        match self.post_success {
            PostSuccess::Standard | PostSuccess::Conflict => None,
            PostSuccess::Created => Some(StatusCode::CREATED),
            PostSuccess::Accepted => Some(StatusCode::ACCEPTED),
        }
    }
}

/// Application service view. Services require a session by default.
/// Opt into anonymous reads with [`Route::public`]. Dynamic parameters are
/// positive integer keys unless explicitly declared otherwise. Your handler
/// remains responsible for authorizing the selected objects.
pub struct Route<V = Context> {
    pub(crate) name: String,
    path: String,
    body: BodyKind,
    repeated: crate::forms::Repeated,
    handler: Handler<V>,
    contract: Contract,
}

impl<V: 'static> Route<V> {
    fn view<F, Fut>(
        name: &str,
        path: &str,
        method: Method,
        input: Option<JsonInput>,
        output: Output,
        f: F,
    ) -> Self
    where
        F: Fn(V) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self {
            name: name.into(),
            path: path.into(),
            repeated: Default::default(),
            body: if input.is_some() {
                BodyKind::Json
            } else {
                BodyKind::Empty
            },
            handler: Arc::new(move |ctx| Box::pin(f(ctx))),
            contract: Contract {
                method,
                public: false,
                guest: None,
                api_token: false,
                webhook: None,
                query: vec![],
                headers: vec![],
                path: vec![],
                input: input.map(|input| input.0),
                output,
                lifecycle: Default::default(),
                body_limit: None,
                read_timeout: None,
                rate_limit: None,
                paged: false,
                conditional: false,
                typed_keys: None,
                post_success: PostSuccess::Standard,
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

    /// Share one non-sensitive text header with this handler and its
    /// middleware. A plain string declares an optional singleton. CORS
    /// permission is separate. Signed webhooks keep their own header list.
    pub fn header(mut self, param: impl Into<HeaderParam>) -> Self {
        self.contract.headers.push(param.into());
        self
    }

    /// Expose the page parameter in the route's query and OpenAPI.
    pub fn paged(mut self) -> Self {
        self.contract.paged = true;
        self
    }

    /// Lower the application JSON byte limit for this operation. For a
    /// multipart command this limits the data part. File limits are separate.
    pub fn body_limit(mut self, bytes: usize) -> Self {
        self.contract.body_limit = Some(bytes);
        self
    }

    /// Lower the time budget for receiving this request's body.
    pub fn read_timeout(mut self, duration: Duration) -> Self {
        self.contract.read_timeout = Some(duration);
        self
    }

    /// Limit calls admitted to this protected handler per authenticated
    /// account. The fixed window starts with the first call. Each started
    /// application has its own counters, independent of login attempts.
    /// They are not shared across processes or retained across restarts.
    pub fn rate_limit(mut self, requests: u32, window: Duration) -> Self {
        self.contract.rate_limit = Some((requests, window));
        self
    }

    pub(crate) fn bind(
        mut self,
        registry: &mut Registry,
        view: impl Fn(Context) -> V + Send + Sync + 'static,
    ) -> Result<()> {
        // DELETE has no request body but uses the same credential
        // requirements as the other writes.
        let write = self.contract.method != Method::GET;
        if self.contract.conditional
            && (write
                || !matches!(self.contract.output, Output::Json(_))
                || self
                    .contract
                    .headers
                    .iter()
                    .any(|p| p.name.eq_ignore_ascii_case("if-none-match")))
        {
            return Err(Error::Schema(format!(
                "{}: conditional() requires a JSON GET and owns If-None-Match",
                self.name
            )));
        }
        if self.contract.post_success == PostSuccess::Conflict {
            return Err(Error::Schema(format!(
                "{}: choose either created() or accepted() for a POST",
                self.name
            )));
        }
        if (self.contract.additional_success().is_some() && self.contract.method != Method::POST)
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
        if self.contract.method != Method::POST && self.body == BodyKind::CommandImage {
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
        if self.contract.api_token
            && (self.contract.public
                || self.contract.guest.is_some()
                || !matches!(self.contract.output, Output::Json(_) | Output::Empty)
                || !matches!(self.body, BodyKind::Json | BodyKind::Empty))
        {
            return Err(Error::Schema(format!(
                "{}: API tokens require a protected JSON service",
                self.name
            )));
        }
        if let Some((requests, window)) = self.contract.rate_limit
            && (self.contract.public || requests == 0 || window.is_zero())
        {
            return Err(Error::Schema(format!(
                "{}: rate_limit requires a protected route, positive request count and nonzero window",
                self.name
            )));
        }
        self.validate_webhook()?;
        self.contract.validate_params(&self.path)?;
        self.contract.compile_bodies(&self.name)?;
        self.contract.validate_input(&self.name, self.body)?;
        let format = if matches!(self.contract.output, Output::Html) {
            Format::Html
        } else {
            Format::Api
        };
        self.contract.lifecycle.prepare(&self.name, format)?;
        registry.endpoints.push(Endpoint {
            origin: registry.origin,
            path: self.path,
            name: self.name,
            namespace: None,
            #[cfg(feature = "i18n")]
            translation_scope: None,
            operation_id: None,
            write_alias: None,
            list_query: None,
            resource_key: None,
            format,
            method: self.contract.method.clone(),
            body: self.body,
            repeated: self.repeated,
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
        Self::view(
            name,
            path,
            Method::GET,
            None,
            Output::List(Fields::new(M::FIELDS)),
            f,
        )
        .paged()
    }
    /// A resource list with an optional `after` token. Return a serialized
    /// [crate::data::CursorPage] using [crate::Objects::cursor_page].
    pub fn cursor_list<F, Fut>(name: &'static str, path: &str, f: F) -> Self
    where
        F: Fn(crate::ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::GET,
            None,
            Output::Cursor(Fields::new(M::FIELDS)),
            f,
        )
        .query("after")
    }
    /// Bind an HTML guide to the same policy and projection as a JSON list.
    pub fn list_page<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(crate::ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, Method::GET, None, Output::Html, f).paged()
    }

    pub(crate) fn projection(
        &mut self,
        projection: Fields,
        organization: Option<PathKind>,
    ) -> Result<()> {
        if let Output::List(fields) | Output::Cursor(fields) = &mut self.contract.output {
            *fields = projection;
        }
        let Some(kind) = organization else {
            return Ok(());
        };
        if self.contract.public
            || !self.path.split('/').any(|part| part == "{org}")
            || self.contract.path_kind("org") != kind
        {
            return Err(Error::Schema(format!(
                "{}: an organization list requires a protected route with an {{org}} parameter matching the organization key",
                self.name
            )));
        }
        // Check membership before any application code, including handlers
        // that return a constant response or never access objects().
        let handler = self.handler.clone();
        self.handler = Arc::new(move |mut view| {
            let handler = handler.clone();
            Box::pin(async move {
                view.authorize(false).await?;
                handler(view).await
            })
        });
        Ok(())
    }
}

impl Route {
    /// Require an opaque bearer token issued for this operation. This is
    /// for non-browser clients, without cookies, Origin or CSRF headers.
    /// The application still authorizes the command's actor and target.
    #[must_use]
    pub fn api_token(mut self) -> Self {
        self.contract.api_token = true;
        self
    }

    pub fn get<F, Fut>(name: &str, path: &str, output: SchemaFn, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::GET,
            None,
            Output::Json(JsonBody::declared(output)),
            f,
        )
    }
    /// Compare If-None-Match with a weak ETag computed from the validated
    /// JSON representation of this GET or HEAD. Authorization, the handler
    /// and all field checks run before comparison. A match returns a bodyless
    /// 304. This retains the normal private, no-store response policy.
    /// Do not also declare the header or set an ETag in the handler.
    pub fn conditional(mut self) -> Self {
        self.contract.conditional = true;
        self
    }

    /// Return a binary attachment. Session and public-read behavior match GET.
    pub fn download<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::GET,
            None,
            Output::Download("application/octet-stream"),
            f,
        )
    }

    /// Return a UTF-8 CSV attachment using Response::csv_attachment.
    #[cfg(feature = "csv")]
    pub fn csv<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::GET,
            None,
            Output::Download("text/csv"),
            f,
        )
    }

    /// Register an HTML GET page. API-only apps omit this route entirely.
    pub fn page<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, Method::GET, None, Output::Html, f)
    }

    /// Read a JSON object using a schema function or the same Form used
    /// for HTML. When given a form, bind and normalize before the handler.
    pub fn post<F, Fut>(
        name: &str,
        path: &str,
        input: impl Into<JsonInput>,
        output: SchemaFn,
        f: F,
    ) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::POST,
            Some(input.into()),
            Output::Json(JsonBody::declared(output)),
            f,
        )
    }

    /// Accept a partial JSON object. Declare its writable `properties` and
    /// `additionalProperties: false`. A handler can use `#[serde(default)]`
    /// with [crate::data::Change] to distinguish omission from an explicit null.
    pub fn patch<F, Fut>(
        name: &str,
        path: &str,
        input: impl Into<JsonInput>,
        output: SchemaFn,
        f: F,
    ) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::PATCH,
            Some(input.into()),
            Output::Json(JsonBody::declared(output)),
            f,
        )
    }

    /// Explicitly register a whole-representation replacement. Supply a
    /// closed JSON object schema whose `required` list contains every input
    /// property, including nullable ones. The handler applies the replacement.
    pub fn put_replace<F, Fut>(
        name: &str,
        path: &str,
        input: impl Into<JsonInput>,
        output: SchemaFn,
        f: F,
    ) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::PUT,
            Some(input.into()),
            Output::Json(JsonBody::declared(output)),
            f,
        )
    }

    /// DELETE accepts no body and returns 204 on success. Declare any
    /// expected revision with [Route::query].
    pub fn delete<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self::view(
            name,
            path,
            Method::DELETE,
            None,
            Output::Empty,
            move |ctx| {
                let work = f(ctx);
                async move {
                    work.await?;
                    Ok(Response::empty())
                }
            },
        )
    }
    /// The first delivery can return 201 while an idempotent replay uses 200.
    pub fn created(mut self) -> Self {
        self.contract.allow(PostSuccess::Created);
        self
    }
    /// Allow a JSON POST to return 202 when processing is pending, in
    /// addition to 200 for a replay. Both replies use the declared schema.
    /// The handler decides the status and owns durability and deduplication.
    /// Mutually exclusive with [Self::created].
    pub fn accepted(mut self) -> Self {
        self.contract.allow(PostSuccess::Accepted);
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
        Self::view(name, path, Method::GET, None, Output::Image, f)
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
    /// A conversion failure points to declared input fields and array indexes.
    /// The rejected value and deserializer message stay out of the response.
    pub fn input<T: DeserializeOwned>(&mut self) -> Result<T> {
        let fields = std::mem::take(&mut self.data);
        crate::input::typed(fields, self.input_schema())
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
