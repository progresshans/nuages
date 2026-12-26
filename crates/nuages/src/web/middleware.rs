//! App-wide admission and completion hooks. They cannot consume a body,
//! bypass authentication, or turn a committed operation into a retry.
use crate::{Error, Result};
use axum::http::Method;
use futures_util::FutureExt;
use std::{panic::AssertUnwindSafe, pin::Pin, sync::Arc};

/// Request metadata available before authentication. No raw URL, query
/// values, credentials or body are shared with middleware.
#[derive(Clone, Debug)]
pub struct RequestInfo {
    method: Method,
    route: Option<Arc<str>>,
    pattern: Option<Arc<str>>,
    language: Option<&'static str>,
    id: Arc<str>,
}

impl RequestInfo {
    pub fn method(&self) -> &str {
        self.method.as_str()
    }

    /// Registered operation name. Unmatched paths, unsupported methods and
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
}

type Guard = dyn Fn(RequestInfo) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync;
type Observer = dyn Fn(&RequestInfo, u16) + Send + Sync;

/// A request guard and optional completion observer for [crate::App::middleware].
pub struct Middleware {
    before: Box<Guard>,
    after: Option<Box<Observer>>,
}

impl Middleware {
    /// Run after trusted-host validation and before reading the session or
    /// body. Returning an error skips later middleware and the handler.
    pub fn new<F, Fut>(before: F) -> Self
    where
        F: Fn(RequestInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            before: Box::new(move |request| Box::pin(before(request))),
            after: None,
        }
    }

    /// Observe completed responses in reverse registration order, including
    /// errors from this guard. Keep the observer short and synchronous.
    pub fn after(mut self, observe: impl Fn(&RequestInfo, u16) + Send + Sync + 'static) -> Self {
        self.after = Some(Box::new(observe));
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
            entered: 0,
            request: (!layers.is_empty()).then(|| RequestInfo {
                method: method.clone(),
                route: route.map(|ep| Arc::from(ep.name.as_str())),
                pattern: route.map(|ep| Arc::from(ep.path.as_str())),
                language: None,
                id: Arc::from(id),
            }),
        }
    }

    pub async fn enter(&mut self) -> Result<()> {
        if let Some(request) = &self.request {
            for layer in self.layers {
                self.entered += 1;
                guarded(async { (layer.before)(request.clone()).await }).await?;
            }
        }
        Ok(())
    }

    pub fn finish(mut self, status: u16, language: Option<&'static str>) {
        if let Some(request) = &mut self.request {
            request.language = language;
            for layer in self.layers[..self.entered].iter().rev() {
                if let Some(observe) = &layer.after
                    && std::panic::catch_unwind(AssertUnwindSafe(|| observe(request, status)))
                        .is_err()
                {
                    tracing::error!(request_id=%request.request_id(), "middleware observer panicked");
                }
            }
        }
    }
}
