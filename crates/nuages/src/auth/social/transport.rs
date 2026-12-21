//! OAuth exchanges never follow redirects or retry credential-bearing
//! requests. Keep provider bodies and transport details out of errors.
use super::{Error, Kind, Result};
#[cfg(feature = "github")]
use oauth2::{HttpRequest, HttpResponse, http, reqwest};
#[cfg(not(feature = "github"))]
use openidconnect::{HttpRequest, HttpResponse, http, reqwest};
use std::time::Duration;

pub(in crate::auth) fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(!cfg!(test))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .timeout(Duration::from_secs(8))
        .user_agent("Nuages")
        .build()
        .map_err(|_| Error::Unavailable)
}

pub(in crate::auth) async fn token_request(
    client: reqwest::Client,
    request: HttpRequest,
    kind: Kind,
) -> Result<HttpResponse> {
    let response = client
        .execute(request.try_into().map_err(|_| Error::Internal)?)
        .await
        .map_err(|_| Error::Unavailable)?;
    let mut result = HttpResponse::new(Vec::new());
    *result.headers_mut() = response.headers().clone();
    *result.body_mut() = bounded_body(response, kind).await?;
    Ok(result)
}

pub(in crate::auth) async fn bounded_body(
    mut response: reqwest::Response,
    kind: Kind,
) -> Result<Vec<u8>> {
    if response.status().is_server_error()
        || matches!(
            response.status(),
            http::StatusCode::TOO_MANY_REQUESTS | http::StatusCode::REQUEST_TIMEOUT
        )
    {
        return Err(Error::Unavailable);
    }
    if response.status() != http::StatusCode::OK {
        return Err(kind.denied());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
        if body.len() + chunk.len() > 64 * 1024 {
            return Err(Error::Unavailable);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
