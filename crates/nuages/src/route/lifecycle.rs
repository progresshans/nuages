//! A service version describes an explicitly registered route. Dates
//! announce a compatibility window and never turn off a live handler.
use super::Route;
use crate::{Date, Error, Result, web::Format};
use axum::http::{HeaderMap, HeaderValue};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Lifecycle {
    version: Option<String>,
    dates: Option<(String, String)>,
    duplicate: bool,
    headers: HeaderMap,
}

impl<V: 'static> Route<V> {
    /// Label this API operation in OpenAPI and the `API-Version` response
    /// header. Register each version's URL and operation name explicitly.
    pub fn version(mut self, label: &str) -> Self {
        let metadata = &mut self.contract.lifecycle;
        metadata.duplicate |= metadata.version.replace(label.into()).is_some();
        self
    }

    /// Announce deprecation and the planned end of support. Both dates
    /// use `YYYY-MM-DD` at midnight UTC. This does not remove the route.
    pub fn deprecated(mut self, since: &str, sunset: &str) -> Self {
        let metadata = &mut self.contract.lifecycle;
        metadata.duplicate |= metadata
            .dates
            .replace((since.into(), sunset.into()))
            .is_some();
        self
    }
}

impl Lifecycle {
    pub(crate) fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub(super) fn prepare(&mut self, route: &str, format: Format) -> Result<()> {
        if self.version.is_none() && self.dates.is_none() {
            return Ok(());
        }
        if self.duplicate || format != Format::Api {
            return Err(Error::Schema(format!(
                "{route}: declare each version or deprecation once on an API operation"
            )));
        }
        if let Some(version) = &self.version {
            let invalid = || {
                Error::Schema(format!(
                    "{route}: use a nonempty API version with ASCII letters, digits, dots, underscores or hyphens"
                ))
            };
            if version.is_empty()
                || !version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err(invalid());
            }
            self.headers.insert(
                "api-version",
                HeaderValue::from_str(version).map_err(|_| invalid())?,
            );
        }
        if let Some((start, end)) = &self.dates {
            let invalid = || {
                Error::Schema(format!(
                    "{route}: expected deprecation and later sunset dates in YYYY-MM-DD"
                ))
            };
            let since: Date = start.parse().map_err(|_| invalid())?;
            let until: Date = end.parse().map_err(|_| invalid())?;
            if since >= until {
                return Err(invalid());
            }
            // Deprecation is a structured date. Sunset uses an HTTP date.
            let deprecated = format!("@{}", since.raw() * 86_400);
            let sunset = jiff::Timestamp::from_second(until.raw() * 86_400)
                .map_err(|_| invalid())?
                .strftime("%a, %d %b %Y %H:%M:%S GMT")
                .to_string();
            self.headers.insert(
                "deprecation",
                HeaderValue::from_str(&deprecated).map_err(|_| invalid())?,
            );
            self.headers.insert(
                "sunset",
                HeaderValue::from_str(&sunset).map_err(|_| invalid())?,
            );
        }
        Ok(())
    }

    pub(crate) fn apply(&self, headers: &mut HeaderMap) {
        for (name, value) in &self.headers {
            headers.insert(name, value.clone());
        }
    }

    pub(crate) fn describe(&self, operation: &mut Value, shared: &Value) -> Result<()> {
        if self.headers.is_empty() {
            return Ok(());
        }
        if let Some(version) = &self.version {
            operation["x-api-version"] = version.as_str().into();
        }
        if let Some((start, end)) = &self.dates {
            operation["deprecated"] = true.into();
            operation["x-deprecated-since"] = start.as_str().into();
            operation["x-sunset"] = end.as_str().into();
        }
        if let Some(responses) = operation["responses"].as_object_mut() {
            for response in responses.values_mut() {
                // Dispatch applies these headers even on authentication,
                // validation and rate-limit failures. Materialize only this
                // operation's response so shared headers stay unchanged.
                if let Some(reference) = response["$ref"].as_str() {
                    let key = reference
                        .strip_prefix("#/components/responses/")
                        .ok_or(Error::Internal)?;
                    *response = shared.get(key).ok_or(Error::Internal)?.clone();
                }
                for name in ["API-Version", "Deprecation", "Sunset"] {
                    if let Some(value) = self.headers.get(name).and_then(|v| v.to_str().ok()) {
                        response["headers"][name] = json!({
                            "required":true,"schema":{"type":"string","const":value}
                        });
                    }
                }
            }
        }
        Ok(())
    }
}
