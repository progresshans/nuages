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

use super::{Context, Response, dispatch, rate::Limiter};
use crate::{
    Check, Error, Result,
    app::Runtime,
    route::{Contract, PathKind},
    spec::Operation,
};

type ListQuery = Arc<dyn Fn(&crate::input::Fields) -> Result<()> + Send + Sync>;

pub(crate) type Handler<V = Context> =
    Arc<dyn Fn(V) -> Pin<Box<dyn Future<Output = Result<Response>> + Send>> + Send + Sync>;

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
    #[cfg(feature = "files")]
    Files(&'static str),
    #[cfg(feature = "images")]
    Upload {
        limit: usize,
    },
}

#[derive(Clone)]
pub(crate) struct Endpoint {
    pub origin: crate::app::Registration,
    pub path: String,
    pub method: Method,
    pub name: String,
    pub namespace: Option<&'static str>,
    #[cfg(feature = "i18n")]
    pub translation_scope: Option<Arc<crate::i18n::Scope>>,
    // Generated resources choose their public ID before short URL aliases
    // are resolved. An explicit service already has its own stable name.
    pub operation_id: Option<String>,
    // Two transport surfaces can submit the same logical operation.
    pub(crate) write_alias: Option<&'static str>,
    pub list_query: Option<ListQuery>,
    pub resource_key: Option<ResourceKeys>,
    pub spec: Option<Operation>,
    pub format: Format,
    pub body: BodyKind,
    pub repeated: crate::forms::Repeated,
    pub handler: Handler,
}

// A generated record and its organization can use different key types.
// Custom services declare each capture independently, even one called org.
#[derive(Clone, Copy)]
pub(crate) struct ResourceKeys {
    id: PathKind,
    organization: Option<PathKind>,
}

fn path_kind(
    service: Option<&Contract>,
    resource_key: Option<ResourceKeys>,
    name: &str,
) -> Option<PathKind> {
    if let Some(contract) = service {
        return Some(contract.path_kind(name));
    }
    match name {
        "id" => Some(resource_key?.id),
        "org" => resource_key?.organization,
        "file_id" => Some(PathKind::FileId),
        _ => None,
    }
}

impl Endpoint {
    pub(crate) fn write_action(&self) -> &str {
        match self.write_alias {
            Some(name) => name,
            None => &self.name,
        }
    }

    pub(crate) fn operation_id(&self) -> &str {
        self.operation_id.as_deref().unwrap_or(&self.name)
    }

    pub(crate) fn for_resource(mut self, id: PathKind, organization: Option<PathKind>) -> Self {
        self.resource_key = Some(ResourceKeys { id, organization });
        self
    }

    pub(crate) fn organization_kind(&self) -> Option<PathKind> {
        self.resource_key?.organization
    }

    pub(crate) fn valid_resource_base(path: &str, org: Option<PathKind>) -> bool {
        if !path.starts_with('/') || !path.ends_with('/') || path.contains("//") {
            return false;
        }
        let mut captured = false;
        for part in path.split('/') {
            if part == "{org}" && !captured && matches!(org, Some(PathKind::Key | PathKind::Uuid)) {
                captured = true;
            } else if !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            {
                return false;
            }
        }
        captured == org.is_some()
    }

    pub(crate) fn webhook(&self) -> Option<&crate::Webhook> {
        self.service().and_then(|service| service.webhook.as_ref())
    }

    pub(crate) fn api_token(&self) -> bool {
        self.service().is_some_and(|service| service.api_token)
    }

    pub(crate) fn path_kind(&self, name: &str) -> Option<PathKind> {
        path_kind(self.service().map(Arc::as_ref), self.resource_key, name)
    }

    pub(crate) fn service(&self) -> Option<&Arc<Contract>> {
        match &self.spec {
            Some(Operation::Service(contract)) => Some(contract),
            _ => None,
        }
    }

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
            origin: Default::default(),
            path: path.into(),
            method,
            name: name.into(),
            namespace: None,
            #[cfg(feature = "i18n")]
            translation_scope: None,
            operation_id: None,
            write_alias: None,
            list_query: None,
            resource_key: None,
            spec,
            format,
            body,
            repeated: Default::default(),
            handler: Arc::new(move |ctx| Box::pin(handler(ctx))),
        }
    }
}

pub(crate) fn valid_base(path: &str) -> bool {
    Endpoint::valid_resource_base(path, None)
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

#[derive(Default)]
pub(crate) struct Catalog {
    pub(crate) languages: Vec<&'static str>,
    paths: BTreeMap<String, Arc<NamedPath>>,
}

struct NamedPath {
    canonical: String,
    pattern: String,
    service: Option<Arc<Contract>>,
    resource_key: Option<ResourceKeys>,
    list_query: Option<ListQuery>,
}

impl Catalog {
    // Configuration and reverse links use the same alias table. Public
    // OpenAPI IDs are deliberately not lookup keys for route permissions.
    pub(super) fn endpoint<'a>(
        &self,
        name: &str,
        endpoints: &'a [Endpoint],
    ) -> Option<&'a Endpoint> {
        let target = self.paths.get(name)?;
        endpoints.iter().find(|ep| ep.name == target.canonical)
    }

    pub(crate) fn language(&self, tag: &str) -> Option<&'static str> {
        self.languages
            .iter()
            .copied()
            .find(|l| l.eq_ignore_ascii_case(tag))
    }

    pub(crate) fn index(
        &mut self,
        endpoints: &mut [Endpoint],
        issues: &mut Vec<Check>,
    ) -> Result<()> {
        let mut first = None;
        let mut reject = |check, error| {
            issues.push(check);
            first.get_or_insert(error);
        };
        // Resolve short aliases for reverse links after API-only filtering.
        // Never silently retarget an explicit name or change a public ID.
        let mut seen = BTreeMap::new();
        let mut shared = BTreeSet::new();
        let mut rejected = BTreeSet::new();
        for (index, ep) in endpoints.iter().enumerate() {
            if let Some(other) = seen.insert(&ep.name, ep) {
                if other.namespace.is_none() || ep.namespace.is_none() {
                    reject(
                        Check::error(
                            "nuages.route.name",
                            "Conflicting route name.",
                            "Give both resources a namespace or rename the explicit route.",
                        )
                        .subject(&ep.name)
                        .at(ep.origin)
                        .related(other.origin),
                        Error::Schema(format!(
                            "route name {} conflicts at {} ({}) and {} ({}). Give both resources a namespace or rename the explicit route",
                            ep.name, other.path, other.origin, ep.path, ep.origin
                        )),
                    );
                    rejected.insert(index);
                    continue;
                }
                shared.insert(ep.name.clone());
            }
        }
        let mut shapes = BTreeMap::new();
        let mut registered = BTreeMap::new();
        let mut operations = BTreeMap::new();
        let mut named = BTreeMap::new();
        for (index, ep) in endpoints.iter_mut().enumerate() {
            if rejected.contains(&index) {
                continue;
            }
            let origin = std::mem::take(&mut ep.origin);
            let shape = match route_shape(&ep.path) {
                Ok(shape) => shape,
                Err(err) => {
                    reject(Check::error("nuages.route.path", "Invalid route path.",
                        "Start with a slash, remove empty segments and use distinct whole-segment captures.")
                        .subject(&ep.name).at(origin), origin.explain(err, "route", &ep.name));
                    continue;
                }
            };
            // Runtime identity is independent of sibling mounts. Only the
            // availability of an unqualified alias depends on uniqueness.
            let short = ep.namespace.map(|ns| {
                let full = format!("{ns}.{}", ep.name);
                std::mem::replace(&mut ep.name, full)
            });
            let path = Arc::new(NamedPath {
                canonical: ep.name.clone(),
                pattern: ep.path.clone(),
                service: ep.service().cloned(),
                resource_key: ep.resource_key,
                list_query: ep.list_query.clone(),
            });
            let mut add = |name: &str| {
                if name.is_empty() {
                    reject(
                        Check::error(
                            "nuages.route.name",
                            "Empty route name.",
                            "Choose a unique route name.",
                        )
                        .at(origin),
                        Error::Schema(format!("empty route name for {} ({origin})", ep.path)),
                    );
                    return false;
                }
                if let Some((other, previous)) =
                    named.insert(name.to_owned(), (path.clone(), origin))
                {
                    reject(
                        Check::error(
                            "nuages.route.name",
                            "Duplicate qualified route name.",
                            "Rename one of the two declarations.",
                        )
                        .subject(name)
                        .at(origin)
                        .related(previous),
                        Error::Schema(format!(
                            "duplicate route name {name} for {} ({previous}) and {} ({origin})",
                            other.pattern, ep.path
                        )),
                    );
                    return false;
                }
                true
            };
            if !add(&ep.name) {
                continue;
            }
            if let Some(alias) = short
                && !shared.contains(&alias)
                && !add(&alias)
            {
                continue;
            }
            if let Some((other, operation, previous)) =
                shapes.insert(shape, (&ep.path, &ep.name, origin))
                && *other != ep.path
            {
                reject(
                    Check::error(
                        "nuages.route.overlap",
                        "Overlapping route paths.",
                        "Use one capture name per segment or distinct literal paths.",
                    )
                    .subject(&ep.name)
                    .at(origin)
                    .related(previous),
                    Error::Schema(format!(
                        "overlapping paths {other} ({operation} at {previous}) and {} ({} at {origin})",
                        ep.path, ep.name
                    )),
                );
                continue;
            }
            if let Some((other, previous)) =
                registered.insert((&ep.path, ep.method.as_str()), (&ep.name, origin))
            {
                reject(
                    Check::error(
                        "nuages.route.method",
                        "Duplicate method and path.",
                        "Provide distinct paths for two handlers of the same method.",
                    )
                    .subject(&ep.name)
                    .at(origin)
                    .related(previous),
                    Error::Schema(format!(
                        "{} {} mapped to {other} ({previous}) and {} ({origin})",
                        ep.method, ep.path, ep.name
                    )),
                );
                continue;
            }
            if ep.format == Format::Api
                && let Some((method, path, previous)) =
                    operations.insert(ep.operation_id(), (&ep.method, &ep.path, origin))
            {
                reject(
                    Check::error(
                        "nuages.route.operation_id",
                        "Duplicate OpenAPI operationId.",
                        "Set a distinct operation prefix or override the conflicting ID.",
                    )
                    .subject(ep.operation_id())
                    .at(origin)
                    .related(previous),
                    Error::Schema(format!(
                        "duplicate OpenAPI operationId {} for {method} {path} ({previous}) and {} {} ({origin})",
                        ep.operation_id(),
                        ep.method,
                        ep.path
                    )),
                );
            }
        }
        if let Some(error) = first {
            return Err(error);
        }
        self.paths = named
            .into_iter()
            .map(|(name, (path, _))| (name, path))
            .collect();
        Ok(())
    }

    pub(crate) fn path(&self, name: &str, args: &[(&str, &str)]) -> Result<String> {
        self.link(name, args, &[])
    }

    pub(crate) fn link(
        &self,
        name: &str,
        args: &[(&str, &str)],
        query: &[(&str, &str)],
    ) -> Result<String> {
        let target = self.paths.get(name).ok_or(Error::Invalid("route name"))?;
        let service = target.service.as_deref();
        let mut path = target.pattern.clone();
        for &(key, value) in args {
            let needle = format!("{{{key}}}");
            let kind = path_kind(service, target.resource_key, key)
                .ok_or(Error::Invalid("route parameter"))?;
            if !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                || !path.contains(&needle)
                || !kind.accepts(value)
            {
                return Err(Error::Invalid("route parameter"));
            }
            let encoded: String = form_urlencoded::byte_serialize(value.as_bytes()).collect();
            path = path.replace(&needle, &encoded.replace('+', "%20"));
        }
        if path.contains('{') {
            return Err(Error::Invalid("missing route parameter"));
        }
        if service.is_some() || !query.is_empty() {
            let pairs = query
                .iter()
                .map(|&(key, value)| Ok((key.to_owned(), value.to_owned())));
            let mut values =
                crate::input::fields_from(pairs, |name| service.is_some_and(|c| c.repeated(name)))?;
            if let Some(lang) = values.remove("lang")
                && lang.as_str().and_then(|tag| self.language(tag)).is_none()
            {
                return Err(Error::Invalid("language"));
            }
            if let Some(contract) = service {
                contract.bind_query(&mut values)?;
            } else if let Some(check) = &target.list_query {
                check(&values)?;
            } else if target.resource_key.is_none() || !values.is_empty() {
                return Err(Error::Invalid("unexpected query"));
            }
            if !query.is_empty() {
                path.push('?');
                path.push_str(&super::encode(query.iter().copied()));
            }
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
    let mut guest_limits = BTreeMap::new();
    for (path, routes) in grouped {
        let mut methods = MethodRouter::new();
        let mut allow = vec!["OPTIONS".to_owned()];
        let mut cross_origin = Vec::new();
        // Axum handles HEAD by calling GET by default. A link preview must
        // not redeem the browser's one-use authorization code.
        #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
        let callback = routes.iter().any(|ep| {
            matches!(
                ep.spec,
                Some(Operation::Social(_, crate::spec::SocialStep::Callback))
            )
        });
        #[cfg(not(any(feature = "github", feature = "google", feature = "microsoft")))]
        let callback = false;
        for ep in routes {
            let filter = MethodFilter::try_from(ep.method.clone())
                .map_err(|_| Error::Invalid("HTTP method"))?;
            allow.push(ep.method.to_string());
            if ep.method == Method::GET && !callback {
                allow.push("HEAD".to_owned())
            }
            if state.cors.configured(&ep.name) {
                cross_origin.push((ep.method.clone(), ep.name.clone()));
            }
            let limiter = ep.service().and_then(|service| {
                let (requests, window) = service.rate_limit?;
                let create = || Arc::new(Limiter::new(requests, window));
                Some(match service.guest {
                    Some(form) => guest_limits.entry(form).or_insert_with(create).clone(),
                    None => create(),
                })
            });
            let ep = Arc::new(ep.clone());
            let state = state.clone();
            methods = methods.on(filter, move |req| {
                dispatch::handle(state.clone(), ep.clone(), limiter.clone(), req)
            });
        }
        let allowed = Arc::<str>::from(allow.join(", "));
        if callback {
            let header = allowed.clone();
            let state = state.clone();
            methods = methods
                .head(move |req| dispatch::other(state.clone(), req, Some(header.clone()), None));
        }
        let cross_origin = super::cors::Preflight::from(cross_origin);
        let header = allowed.clone();
        let fallback_state = state.clone();
        let options_state = state.clone();
        methods = methods
            .options(move |req| {
                dispatch::other(
                    options_state.clone(),
                    req,
                    Some(header.clone()),
                    Some(cross_origin.clone()),
                )
            })
            .fallback(move |req| {
                dispatch::other(fallback_state.clone(), req, Some(allowed.clone()), None)
            });
        router = router.route(path, methods);
    }
    Ok(router.fallback(move |req| dispatch::other(state.clone(), req, None, None)))
}
