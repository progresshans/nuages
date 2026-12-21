//! Application-owned endpoints share the app's session, CSRF, routing,
//! request limits and API description. Resource views remain the default
//! when the result comes from a single model.
use crate::{
    Context, Error, Response, Result,
    app::Registry,
    spec::Operation,
    web::{BodyKind, Endpoint, Format},
};
use axum::http::Method;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Returns an OpenAPI 3.1 schema at application assembly, never per request.
pub type SchemaFn = fn() -> Value;

#[derive(Clone, Copy)]
pub(crate) struct Contract {
    pub input: Option<SchemaFn>,
    pub output: SchemaFn,
    pub paged: bool,
    pub created: bool,
    #[cfg(feature = "images")]
    pub image: bool,
}

/// Authenticated JSON service view. Dynamic path segments are typed as
/// positive record keys. Application code authorizes the selected objects.
pub struct Route {
    endpoint: Endpoint,
    contract: Contract,
}

impl Route {
    fn view<F, Fut>(name: &str, path: &str, input: Option<SchemaFn>, output: SchemaFn, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        let (method, body) = if input.is_some() {
            (Method::POST, BodyKind::Json)
        } else {
            (Method::GET, BodyKind::Empty)
        };
        let endpoint = Endpoint::new(name, method, path, Format::Api, body, None, f);
        Self {
            endpoint,
            contract: Contract {
                input,
                output,
                paged: false,
                created: false,
                #[cfg(feature = "images")]
                image: false,
            },
        }
    }
    pub fn get<F, Fut>(name: &str, path: &str, output: SchemaFn, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, None, output, f)
    }
    pub fn post<F, Fut>(name: &str, path: &str, input: SchemaFn, output: SchemaFn, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self::view(name, path, Some(input), output, f)
    }
    /// Expose the page parameter in the route's query and OpenAPI.
    pub fn paged(mut self) -> Self {
        self.contract.paged = true;
        self
    }
    /// The first delivery can return 201 while an idempotent replay uses 200.
    pub fn created(mut self) -> Self {
        self.contract.created = true;
        self
    }
    /// Require a multipart file and a JSON object in the "data" part.
    #[cfg(feature = "images")]
    pub fn with_image(mut self) -> Self {
        self.endpoint.body = BodyKind::CommandImage;
        self
    }
    #[cfg(feature = "images")]
    pub fn image<F, Fut>(name: &str, path: &str, f: F) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        let mut view = Self::get(name, path, || Value::Null, f);
        view.contract.image = true;
        view
    }

    pub(crate) fn install(mut self, registry: &mut Registry) -> Result<()> {
        let write = self.contract.input.is_some();
        if (self.contract.created && !write)
            || (self.contract.paged && write)
            || !self
                .endpoint
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(Error::Schema(format!(
                "invalid service route {}",
                self.endpoint.name
            )));
        }
        #[cfg(feature = "images")]
        if !write && self.endpoint.body == BodyKind::CommandImage {
            return Err(Error::Schema(
                "an image upload requires a POST endpoint".into(),
            ));
        }
        registry.requires_accounts = true;
        self.endpoint.spec = Some(Operation::Service(self.contract));
        registry.endpoints.push(self.endpoint);
        Ok(())
    }
}

impl Context {
    /// Consume a parsed JSON object without reading the body again.
    pub fn input<T: DeserializeOwned>(&mut self) -> Result<T> {
        serde_json::from_value(Value::Object(std::mem::take(&mut self.data)))
            .map_err(|_| Error::field("", "invalid_input"))
    }
    pub fn path_key<M>(&self, name: &str) -> Result<crate::data::Key<M>> {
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
