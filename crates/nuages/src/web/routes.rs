use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::Arc,
};

use axum::{
    Router,
    http::Method,
    routing::{MethodFilter, MethodRouter},
};

use super::{Context, Response, dispatch};
use crate::{
    Error, Result,
    app::{Catalog, Runtime},
    spec::Operation,
};

pub(crate) type Handler =
    Arc<dyn Fn(Context) -> Pin<Box<dyn Future<Output = Result<Response>> + Send>> + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Api,
    Html,
    Static,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyKind {
    Empty,
    Json,
    Form,
    Selection,
    #[cfg(feature = "images")]
    CommandImage,
    #[cfg(feature = "images")]
    Upload {
        limit: usize,
    },
}

#[derive(Clone)]
pub(crate) struct Endpoint {
    pub path: String,
    pub method: Method,
    pub name: String,
    pub spec: Option<Operation>,
    pub format: Format,
    pub body: BodyKind,
    pub handler: Handler,
}

impl Endpoint {
    pub(crate) fn new<F, Fut>(
        name: impl Into<String>,
        method: Method,
        path: impl Into<String>,
        format: Format,
        body: BodyKind,
        spec: Option<Operation>,
        handler: F,
    ) -> Self
    where
        F: Fn(Context) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Self {
            path: path.into(),
            method,
            name: name.into(),
            spec,
            format,
            body,
            handler: Arc::new(move |ctx| Box::pin(handler(ctx))),
        }
    }
}

pub(crate) fn valid_base(path: &str) -> bool {
    path.starts_with('/')
        && path.ends_with('/')
        && !path.contains("//")
        && path.split('/').all(|p| {
            p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        })
}

/// Only a complete path segment may be a parameter. Resolve ambiguous paths
/// before handing routes to Axum, which otherwise panics at registration.
fn route_shape(path: &str) -> Result<String> {
    let bad = || Error::Schema(format!("invalid route {path}"));
    if !path.starts_with('/') || path.contains("//") {
        return Err(bad());
    }
    let mut names = BTreeSet::new();
    let mut shape = vec![];
    for part in path.split('/') {
        if let Some(p) = part.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            if p.is_empty()
                || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !names.insert(p)
            {
                return Err(bad());
            }
            shape.push("{}");
        } else if !matches!(part, "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        {
            shape.push(part);
        } else {
            return Err(bad());
        }
    }
    Ok(shape.join("/"))
}

impl Catalog {
    pub(crate) fn index(&mut self, endpoints: &[Endpoint]) -> Result<()> {
        let mut shapes = BTreeMap::new();
        let mut registered = BTreeMap::new();
        for ep in endpoints {
            if self
                .paths
                .insert(ep.name.clone(), ep.path.clone())
                .is_some()
                || ep.name.is_empty()
            {
                return Err(Error::Schema(format!(
                    "duplicate or empty route name {}",
                    ep.name
                )));
            }
            let shape = route_shape(&ep.path)?;
            if let Some(other) = shapes.insert(shape, &ep.path)
                && *other != ep.path
            {
                return Err(Error::Schema(format!(
                    "overlapping paths {other} and {}",
                    ep.path
                )));
            }
            if let Some(other) = registered.insert((&ep.path, ep.method.as_str()), &ep.name) {
                return Err(Error::Schema(format!(
                    "{} {} mapped to {other} and {}",
                    ep.method, ep.path, ep.name
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn path(&self, name: &str, args: &[(&str, &str)]) -> Result<String> {
        let mut path = self
            .paths
            .get(name)
            .ok_or(Error::Invalid("route name"))?
            .clone();
        for (key, value) in args {
            let needle = format!("{{{key}}}");
            if !path.contains(&needle)
                || value.is_empty()
                || matches!(*value, "." | "..")
                || value.contains(['/', '\\'])
                || value.chars().any(char::is_control)
            {
                return Err(Error::Invalid("route parameter"));
            }
            let encoded: String = form_urlencoded::byte_serialize(value.as_bytes()).collect();
            path = path.replace(&needle, &encoded.replace('+', "%20"));
        }
        if path.contains('{') {
            return Err(Error::Invalid("missing route parameter"));
        }
        Ok(path)
    }
}

pub(crate) fn router(state: Arc<Runtime>, endpoints: &[Endpoint]) -> Result<Router> {
    let mut grouped: BTreeMap<&str, Vec<&Endpoint>> = BTreeMap::new();
    for ep in endpoints {
        grouped.entry(&ep.path).or_default().push(ep)
    }
    let mut router = Router::new();
    for (path, routes) in grouped {
        let mut methods = MethodRouter::new();
        let mut allow = vec!["OPTIONS".to_owned()];
        for ep in routes {
            let filter = MethodFilter::try_from(ep.method.clone())
                .map_err(|_| Error::Invalid("HTTP method"))?;
            allow.push(ep.method.to_string());
            if ep.method == Method::GET {
                allow.push("HEAD".to_owned())
            }
            let ep = Arc::new(ep.clone());
            let state = state.clone();
            methods = methods.on(filter, move |req| {
                dispatch::handle(state.clone(), ep.clone(), req)
            });
        }
        let allowed = Arc::<str>::from(allow.join(", "));
        let header = allowed.clone();
        let fallback_state = state.clone();
        let options_state = state.clone();
        methods = methods
            .options(move |req| {
                dispatch::other(options_state.clone(), req, Some(header.clone()), true)
            })
            .fallback(move |req| {
                dispatch::other(fallback_state.clone(), req, Some(allowed.clone()), false)
            });
        router = router.route(path, methods);
    }
    Ok(router.fallback(move |req| dispatch::other(state.clone(), req, None, false)))
}
