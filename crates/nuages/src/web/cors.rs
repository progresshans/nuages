//! Cross-origin grants are explicit for each API operation, including
//! session and login. Never infer an allowlist from the request itself.
use super::{BodyKind, Catalog, Endpoint, Format, Response, dispatch::single};
use crate::{Error, Result};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, header};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) type Preflight = Arc<[(Method, String)]>;

#[derive(Default)]
pub(crate) struct Cors {
    operations: BTreeMap<String, BTreeMap<String, Grant>>,
}

struct Grant {
    origin: HeaderValue,
    headers: BTreeSet<String>,
}

fn permit(origin: HeaderValue, headers: &mut HeaderMap) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
}

impl Cors {
    pub(crate) fn add(&mut self, origin: &str, names: &[&str], headers: &[&str]) -> Result<()> {
        let invalid = || {
            Error::Schema(
                "CORS requires an exact HTTPS origin or loopback HTTP origin without a path".into(),
            )
        };
        let url = url::Url::parse(origin).map_err(|_| invalid())?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(url.scheme() == "https" || (url.scheme() == "http" && local))
            || origin.contains('*')
            || url.port() == Some(0)
            || url.origin().ascii_serialization() != origin
        {
            return Err(invalid());
        }
        let value = HeaderValue::from_str(origin).map_err(|_| invalid())?;
        if names.is_empty() {
            return Err(Error::Schema("CORS requires named API operations".into()));
        }
        let mut declared = BTreeSet::new();
        for name in headers {
            let header = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| Error::Schema("invalid CORS request header".into()))?;
            let key = header.as_str();
            if matches!(key, "*" | "cookie" | "set-cookie" | "origin" | "host")
                || key.starts_with("access-control-")
                || !declared.insert(key.to_owned())
            {
                return Err(Error::Schema(format!(
                    "reserved or repeated CORS request header {key}"
                )));
            }
        }
        for &name in names {
            let by_origin = self.operations.entry(name.to_owned()).or_default();
            let rule = Grant {
                origin: value.clone(),
                headers: declared.clone(),
            };
            if by_origin.insert(origin.to_owned(), rule).is_some() {
                return Err(Error::Schema(format!("duplicate CORS grant for {name}")));
            }
        }
        Ok(())
    }

    pub(crate) fn resolve(&mut self, catalog: &Catalog, endpoints: &[Endpoint]) -> Result<()> {
        for (name, grants) in std::mem::take(&mut self.operations) {
            let ep = catalog
                .endpoint(&name, endpoints)
                .filter(|e| e.format == Format::Api || e.name == "openapi")
                .ok_or_else(|| {
                    Error::Schema(format!(
                        "unknown or ambiguous CORS route {name}. Use a qualified API route name"
                    ))
                })?;
            if ep.webhook().is_some() {
                return Err(Error::Schema(format!(
                    "{name}: webhooks do not accept CORS grants"
                )));
            }
            if ep.api_token() {
                return Err(Error::Schema(format!(
                    "{name}: API tokens do not accept browser credentials or CORS grants"
                )));
            }
            if ep.method != Method::GET {
                for grant in grants.values() {
                    if !grant.headers.contains("x-csrf-token")
                        || (ep.body == BodyKind::Json && !grant.headers.contains("content-type"))
                    {
                        return Err(Error::Schema(format!(
                            "{name}: cross-origin writes require X-CSRF-Token and JSON bodies also require Content-Type"
                        )));
                    }
                }
            }
            // A full name and its short alias can grant different origins,
            // but must never give the same origin conflicting header sets.
            let resolved = self.operations.entry(ep.name.clone()).or_default();
            for (origin, grant) in grants {
                if resolved.insert(origin, grant).is_some() {
                    return Err(Error::Schema(format!(
                        "duplicate CORS grant for {}",
                        ep.name
                    )));
                }
            }
        }
        Ok(())
    }

    pub(super) fn configured(&self, name: &str) -> bool {
        self.operations.contains_key(name)
    }

    fn grant(&self, name: &str, origin: &str) -> Option<&Grant> {
        self.operations.get(name)?.get(origin)
    }

    /// Validate writes even when CORS is disabled. An explicit grant can
    /// authorize a second Origin but never substitutes for the CSRF token.
    pub(super) fn check(
        &self,
        local: &str,
        name: &str,
        method: &Method,
        headers: &HeaderMap,
    ) -> Result<Option<HeaderValue>> {
        let write = !matches!(*method, Method::GET | Method::HEAD);
        if !write && !self.configured(name) {
            return Ok(None);
        }
        let origin = single(headers, "origin")?;
        if origin == Some(local) || (!write && origin.is_none()) {
            return Ok(None);
        }
        let denied = if write { Error::Csrf } else { Error::Forbidden };
        let grant = origin
            .and_then(|origin| self.grant(name, origin))
            .ok_or(denied)?;
        Ok(Some(grant.origin.clone()))
    }

    pub(super) fn finish(
        &self,
        ep: &Endpoint,
        grant: Option<HeaderValue>,
        headers: &mut HeaderMap,
    ) {
        let name = &ep.name;
        if self.configured(name) {
            headers.append(header::VARY, HeaderValue::from_static("Origin"));
        }
        if let Some(origin) = grant {
            let expose_tag = ep.service().is_some_and(|c| c.conditional)
                && origin
                    .to_str()
                    .ok()
                    .and_then(|s| self.grant(name, s))
                    .is_some_and(|g| g.headers.contains("if-none-match"));
            permit(origin, headers);
            let exposed = if expose_tag {
                "X-Request-ID, WWW-Authenticate, Retry-After, API-Version, Deprecation, Sunset, ETag"
            } else {
                "X-Request-ID, WWW-Authenticate, Retry-After, API-Version, Deprecation, Sunset"
            };
            headers.insert(
                header::ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static(exposed),
            );
        }
    }

    pub(super) fn options(
        &self,
        operations: &[(Method, String)],
        headers: &HeaderMap,
    ) -> Result<Response> {
        let mut response = Response::empty();
        let requested = single(headers, "access-control-request-headers")?;
        let Some(method) = single(headers, "access-control-request-method")? else {
            if requested.is_some() {
                return Err(Error::Invalid("missing preflight method"));
            }
            return Ok(response);
        };
        let origin =
            single(headers, "origin")?.ok_or(Error::Invalid("missing preflight origin"))?;
        let operation = operations
            .iter()
            .find(|(m, _)| m.as_str() == method || (*m == Method::GET && method == "HEAD"))
            .ok_or(Error::Forbidden)?;
        let grant = self.grant(&operation.1, origin).ok_or(Error::Forbidden)?;

        let mut approved = BTreeSet::new();
        if let Some(requested) = requested {
            for name in requested.split(',') {
                let name = HeaderName::from_bytes(name.trim().as_bytes())
                    .map_err(|_| Error::Invalid("invalid preflight header"))?;
                if !grant.headers.contains(name.as_str()) {
                    return Err(Error::Forbidden);
                }
                approved.insert(name.as_str().to_owned());
            }
        }
        let headers = response.0.headers_mut();
        permit(grant.origin.clone(), headers);
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_str(method).map_err(|_| Error::Internal)?,
        );
        if !approved.is_empty() {
            let names = approved.into_iter().collect::<Vec<_>>().join(", ");
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_str(&names).map_err(|_| Error::Internal)?,
            );
        }
        Ok(response)
    }
}
