//! Only GitHub.com is trusted here. No discovery, arbitrary issuer URL or
//! caller-provided redirect target enters the authorization code exchange.

use std::time::Duration;

use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet,
    EndpointSet, HttpRequest, HttpResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl,
    TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenType},
    http, reqwest,
};
use serde::Deserialize;

use super::{Error, Result, denied};

const AUTHORIZE: &str = "https://github.com/login/oauth/authorize";
const TOKEN: &str = "https://github.com/login/oauth/access_token";
const USER: &str = "https://api.github.com/user";
type Client = BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

#[derive(Clone)]
pub(in crate::auth) struct Provider {
    pub(super) client_id: String,
    pub(super) secret: String,
    #[cfg(test)]
    pub(super) local: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Profile {
    pub id: i64,
    pub login: String,
}

pub(super) struct Authorization {
    pub url: String,
    pub state: CsrfToken,
    pub verifier: PkceCodeVerifier,
}

impl Provider {
    fn endpoint(&self, url: &'static str) -> String {
        #[cfg(test)]
        if let Some(local) = &self.local {
            return format!(
                "{local}{}",
                match url {
                    TOKEN => "/token",
                    USER => "/user",
                    _ => "/authorize",
                }
            );
        }
        url.into()
    }

    fn client(&self, callback: &str) -> Result<Client> {
        Ok(BasicClient::new(ClientId::new(self.client_id.clone()))
            .set_client_secret(ClientSecret::new(self.secret.clone()))
            .set_auth_type(AuthType::RequestBody)
            .set_auth_uri(AuthUrl::new(self.endpoint(AUTHORIZE)).map_err(|_| Error::Internal)?)
            .set_token_uri(TokenUrl::new(self.endpoint(TOKEN)).map_err(|_| Error::Internal)?)
            .set_redirect_uri(RedirectUrl::new(callback.into()).map_err(|_| Error::Internal)?))
    }

    pub(super) fn authorize(&self, callback: &str) -> Result<Authorization> {
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state) = self
            .client(callback)?
            .authorize_url(|| CsrfToken::new_random_len(32))
            .set_pkce_challenge(challenge)
            .add_extra_param("allow_signup", "false")
            .add_extra_param("prompt", "select_account")
            .url();
        Ok(Authorization {
            url: url.into(),
            state,
            verifier,
        })
    }

    /// No redirects or retries for either secret-bearing request. Drop the
    /// entire provider response (including its error body) at this boundary.
    pub(super) async fn exchange(
        &self,
        callback: &str,
        code: String,
        verifier: String,
    ) -> Result<Profile> {
        let http = reqwest::Client::builder()
            .https_only(!cfg!(test))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .timeout(Duration::from_secs(8))
            .user_agent("Nuages")
            .build()
            .map_err(|_| Error::Unavailable)?;
        let token = self
            .client(callback)?
            .exchange_code(AuthorizationCode::new(code))
            .set_pkce_verifier(PkceCodeVerifier::new(verifier))
            .request_async(&|req| token_request(http.clone(), req))
            .await
            .map_err(|failure| match failure {
                oauth2::RequestTokenError::Request(error) => error,
                // A provider can send a normal OAuth denial as a 200 JSON
                // error document. Never propagate its body or description.
                oauth2::RequestTokenError::Parse(_, ref bytes)
                    if serde_json::from_slice::<serde_json::Value>(bytes)
                        .is_ok_and(|v| v["error"].is_string()) =>
                {
                    denied()
                }
                oauth2::RequestTokenError::ServerResponse(_) => denied(),
                _ => Error::Unavailable,
            })?;
        if token.token_type() != &BasicTokenType::Bearer || token.access_token().secret().is_empty()
        {
            return Err(denied());
        }
        let response = http
            .get(self.endpoint(USER))
            .bearer_auth(token.access_token().secret())
            .header(http::header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let user: Profile = serde_json::from_slice(&bounded_body(response).await?)
            .map_err(|_| Error::Unavailable)?;
        if user.id <= 0
            || user.login.is_empty()
            || user.login.len() > 100
            || !user
                .login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(denied());
        }
        Ok(user)
    }
}

async fn token_request(client: reqwest::Client, request: HttpRequest) -> Result<HttpResponse> {
    let response = client
        .execute(request.try_into().map_err(|_| Error::Internal)?)
        .await
        .map_err(|_| Error::Unavailable)?;
    let mut result = HttpResponse::new(Vec::new());
    *result.headers_mut() = response.headers().clone();
    *result.body_mut() = bounded_body(response).await?;
    Ok(result)
}

async fn bounded_body(mut response: reqwest::Response) -> Result<Vec<u8>> {
    if response.status().is_server_error()
        || matches!(
            response.status(),
            http::StatusCode::TOO_MANY_REQUESTS | http::StatusCode::REQUEST_TIMEOUT
        )
    {
        return Err(Error::Unavailable);
    }
    if response.status() != http::StatusCode::OK {
        return Err(denied());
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
