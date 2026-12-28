//! App-wide admission and completion hooks. They cannot consume a body,
//! bypass authentication, or turn a committed operation into a retry.
use crate::{Error, Result, app::Admitted};
use axum::http::{HeaderName, HeaderValue, Method};
use futures_util::FutureExt;
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    sync::Arc,
};

type Shared = Arc<dyn Any + Send + Sync>;

// Capture only the declared singleton values. Copy strings rather than
// retaining a transport buffer that could also contain credentials.
#[derive(Default, Clone)]
pub(super) struct RequestHeaders(Option<Arc<[(&'static str, String)]>>);

impl fmt::Debug for RequestHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestHeaders(..)")
    }
}

impl RequestHeaders {
    pub(super) fn capture(route: &super::Endpoint, source: &axum::http::HeaderMap) -> Result<Self> {
        let Some(contract) = route.service() else {
            return Ok(Self::default());
        };
        let mut fields = Vec::new();
        for field in &contract.headers {
            let Some(value) = super::dispatch::single(source, field.name)? else {
                if field.required {
                    return Err(Error::Invalid("missing request header"));
                }
                continue;
            };
            if field.max_len.is_some_and(|limit| value.len() > limit)
                || value.bytes().any(|b| b.is_ascii_control())
                || source
                    .get(field.name)
                    .is_some_and(HeaderValue::is_sensitive)
            {
                return Err(Error::Invalid("invalid request header"));
            }
            fields.push((field.name, value.to_owned()));
        }
        Ok(Self((!fields.is_empty()).then(|| Arc::from(fields))))
    }

    pub(super) fn get(&self, name: &str) -> Option<&str> {
        self.0
            .as_ref()?
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Snapshot the bindings of earlier guards. No map is allocated for a
/// request with no providers. A retained RequestInfo cannot change bindings.
#[derive(Clone, Default)]
pub(super) struct RequestData(Option<Arc<HashMap<TypeId, Shared>>>);

impl RequestData {
    pub(super) fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.0.as_ref()?.get(&TypeId::of::<T>())?.downcast_ref()
    }

    fn insert(&mut self, value: Shared) {
        let key = value.as_ref().type_id();
        Arc::make_mut(self.0.get_or_insert_with(Arc::default)).insert(key, value);
    }
}

impl fmt::Debug for RequestData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestData(..)")
    }
}

/// Request metadata available before authentication. No raw URL, query
/// values, credentials or body are shared with middleware.
#[derive(Clone, Debug)]
pub struct RequestInfo {
    method: Method,
    route: Option<Arc<str>>,
    pattern: Option<Arc<str>>,
    language: Option<&'static str>,
    id: Arc<str>,
    data: RequestData,
    headers: RequestHeaders,
}

impl RequestInfo {
    /// Read a public header declared on the matched route. All other
    /// headers, including credentials, are absent.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }

    pub fn method(&self) -> &str {
        self.method.as_str()
    }

    /// Canonical route name, including any generated resource namespace.
    /// Unmatched paths, unsupported methods and
    /// automatically handled OPTIONS have no application handler.
    pub fn route_name(&self) -> Option<&str> {
        self.route.as_deref()
    }

    /// The registered path template, never the concrete URL or query.
    pub fn route_pattern(&self) -> Option<&str> {
        self.pattern.as_deref()
    }

    /// Available on completion of a matched route. Before admission the
    /// request's language selection has not yet been processed.
    pub fn language(&self) -> Option<&'static str> {
        self.language
    }

    pub fn request_id(&self) -> &str {
        &self.id
    }

    /// Before admission only earlier providers are visible. Completion
    /// hooks see all providers that returned successfully for this request.
    pub fn request_data<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.data.get()
    }
}

/// Application response additions. No status, body, cookies or existing
/// header values are exposed to a completion hook.
pub struct ResponseHeaders(Vec<(HeaderName, HeaderValue)>);

impl ResponseHeaders {
    /// Use the same allowlist as [crate::Response::with_header]. Existing
    /// handler and inner middleware headers win on name collisions.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        self.0
            .push(super::response::application_header(name, value)?);
        Ok(())
    }
}

type Guard = dyn Fn(RequestInfo) -> Pin<Box<dyn Future<Output = Result<Option<Shared>>> + Send>>
    + Send
    + Sync;
type Observer = dyn Fn(&RequestInfo, u16) + Send + Sync;
type Headers = dyn Fn(&RequestInfo, u16, &mut ResponseHeaders) -> Result<()> + Send + Sync;
type Cancel = dyn Fn(&RequestInfo) + Send + Sync;

/// A request guard and optional completion observer for [crate::App::middleware].
pub struct Middleware {
    before: Box<Guard>,
    provides: Option<TypeId>,
    headers: Option<Box<Headers>>,
    after: Option<Box<Observer>>,
    cancel: Option<Box<Cancel>>,
}

impl Middleware {
    fn layer(before: Box<Guard>, provides: Option<TypeId>) -> Self {
        Self {
            before,
            provides,
            headers: None,
            after: None,
            cancel: None,
        }
    }

    pub(crate) fn conflicts(&self, other: &Self) -> bool {
        self.provides.is_some() && self.provides == other.provides
    }

    /// Run after trusted-host validation and before reading the session or
    /// body. Returning an error skips later middleware and the handler.
    pub fn new<F, Fut>(before: F) -> Self
    where
        F: Fn(RequestInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self::layer(
            Box::new(move |request| {
                let future = before(request);
                Box::pin(async move { future.await.map(|()| None) })
            }),
            None,
        )
    }

    /// Like [Self::new], but publish a typed result to later guards and
    /// [crate::Context::request_data]. Each type may be provided once.
    /// Use a dedicated type per purpose. The value need not implement Clone.
    pub fn provide<T, F, Fut>(before: F) -> Self
    where
        T: Send + Sync + 'static,
        F: Fn(RequestInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        Self::layer(
            Box::new(move |request| {
                let future = before(request);
                Box::pin(async move { Ok(Some(Arc::new(future.await?) as Shared)) })
            }),
            Some(TypeId::of::<T>()),
        )
    }

    /// Add headers before this layer's observer, including on errors. Throw
    /// away this layer's additions on failure. A completed response never
    /// becomes a failed write. Public immutable assets ignore these additions.
    pub fn on_response(
        mut self,
        apply: impl Fn(&RequestInfo, u16, &mut ResponseHeaders) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.headers = Some(Box::new(apply));
        self
    }

    /// Observe completed responses in reverse registration order, including
    /// errors from this guard. Keep the observer short and synchronous.
    pub fn after(mut self, observe: impl Fn(&RequestInfo, u16) + Send + Sync + 'static) -> Self {
        self.after = Some(Box::new(observe));
        self
    }

    /// Called in reverse order when the request future is dropped before a
    /// response is decided. A timeout that produces an HTTP response instead
    /// calls [Self::after]. Keep cleanup synchronous. Never retry a write.
    pub fn on_cancel(mut self, cancel: impl Fn(&RequestInfo) + Send + Sync + 'static) -> Self {
        self.cancel = Some(Box::new(cancel));
        self
    }
}

// Ensure panics in an unwind build take the ordinary 500 response path.
// Wrap the invocation as well as the future returned by application code.
pub(super) async fn guarded<T>(operation: impl Future<Output = Result<T>>) -> Result<T> {
    AssertUnwindSafe(operation)
        .catch_unwind()
        .await
        .unwrap_or(Err(Error::Internal))
}

pub(super) struct Chain<'a> {
    layers: &'a [Middleware],
    // The outer chain owns admission until response or cancellation hooks
    // finish. Transferring the resulting body does not hold this permit.
    slot: Option<Admitted<'a>>,
    entered: usize,
    request: Option<RequestInfo>,
}

impl<'a> Chain<'a> {
    pub fn new(
        layers: &'a [Middleware],
        method: &Method,
        route: Option<&super::Endpoint>,
        id: &str,
    ) -> Self {
        Self {
            layers,
            slot: None,
            entered: 0,
            request: (!layers.is_empty()).then(|| RequestInfo {
                method: method.clone(),
                route: route.map(|ep| Arc::from(ep.name.as_str())),
                pattern: route.map(|ep| Arc::from(ep.path.as_str())),
                language: None,
                id: Arc::from(id),
                data: RequestData::default(),
                headers: RequestHeaders::default(),
            }),
        }
    }

    pub fn admitted(&self) -> bool {
        self.slot.is_some()
    }

    pub async fn enter(&mut self, slot: Admitted<'a>, headers: &RequestHeaders) -> Result<()> {
        self.slot = Some(slot);
        if let Some(request) = &mut self.request {
            request.headers = headers.clone();
            for layer in self.layers {
                self.entered += 1;
                if let Some(value) =
                    guarded(async { (layer.before)(request.clone()).await }).await?
                {
                    request.data.insert(value);
                }
            }
        }
        Ok(())
    }

    pub fn data(&self) -> RequestData {
        self.request
            .as_ref()
            .map(|r| r.data.clone())
            .unwrap_or_default()
    }

    pub fn finish(mut self, response: &mut axum::response::Response, language: &'static str) {
        let Some(mut request) = self.request.take() else {
            return;
        };
        request.language = request.route.is_some().then_some(language);
        let status = response.status().as_u16();
        let shared_asset = response
            .extensions()
            .get::<super::VersionedAsset>()
            .is_some();
        for layer in self.layers[..self.entered].iter().rev() {
            if let Some(apply) = &layer.headers {
                let mut pending = ResponseHeaders(Vec::new());
                match catch_unwind(AssertUnwindSafe(|| apply(&request, status, &mut pending))) {
                    Ok(Ok(())) if !shared_asset => {
                        for (key, value) in pending.0.into_iter().rev() {
                            let target = response.headers_mut();
                            if !target.contains_key(&key) && target.try_insert(key, value).is_err()
                            {
                                tracing::error!(request_id=%request.request_id(), "middleware header capacity exceeded");
                                break;
                            }
                        }
                    }
                    Ok(Ok(())) => (),
                    _ => {
                        tracing::error!(request_id=%request.request_id(), "middleware response headers discarded")
                    }
                }
            }
            if let Some(observe) = &layer.after
                && catch_unwind(AssertUnwindSafe(|| observe(&request, status))).is_err()
            {
                tracing::error!(request_id=%request.request_id(), "middleware observer panicked");
            }
        }
    }
}

impl Drop for Chain<'_> {
    fn drop(&mut self) {
        // finish takes the request before calling any application code.
        let Some(request) = &self.request else { return };
        for layer in self.layers[..self.entered].iter().rev() {
            if let Some(cancel) = &layer.cancel
                && catch_unwind(AssertUnwindSafe(|| cancel(request))).is_err()
            {
                tracing::error!(request_id=%request.request_id(), "middleware cancellation hook panicked");
            }
        }
    }
}
