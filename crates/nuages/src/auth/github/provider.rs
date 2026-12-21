//! Only GitHub.com is trusted here. No discovery, arbitrary issuer URL or
//! caller-provided redirect target enters the authorization code exchange.

use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet,
    EndpointSet, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenType},
};
use serde::{Deserialize, de::DeserializeOwned};

use crate::auth::social::{Authorization, Contact, Profile, Provider, Subject, transport};
use crate::{Error, Result};

const AUTHORIZE: &str = "https://github.com/login/oauth/authorize";
const TOKEN: &str = "https://github.com/login/oauth/access_token";
const USER: &str = "https://api.github.com/user";
const EMAILS: &str = "https://api.github.com/user/emails?per_page=100";
type Client = BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

const ISSUER: &str = "https://github.com/login/oauth";

#[derive(Deserialize)]
struct GithubUser {
    id: i64,
    login: String,
}

#[derive(Deserialize)]
struct GithubEmail {
    email: String,
    primary: bool,
    verified: bool,
}

fn primary_email(entries: Vec<GithubEmail>) -> Option<Contact> {
    let mut primary = entries.into_iter().filter(|entry| entry.primary);
    let entry = primary.next()?;
    if !entry.verified || primary.next().is_some() {
        return None;
    }
    Some(Contact {
        address: entry.email,
        authoritative: false,
    })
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
                    EMAILS => "/user/emails?per_page=100",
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

    pub(in crate::auth) fn github_authorize(
        &self,
        callback: &str,
        ask_email: bool,
    ) -> Result<Authorization> {
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let client = self.client(callback)?;
        let mut request = client.authorize_url(|| CsrfToken::new_random_len(32));
        if ask_email {
            request = request.add_scope(Scope::new("user:email".into()));
        }
        let (url, state) = request
            .set_pkce_challenge(challenge)
            .add_extra_param("allow_signup", "false")
            .add_extra_param("prompt", "select_account")
            .url();
        Ok(Authorization {
            url: url.into(),
            state: state.into_secret(),
            verifier: verifier.into_secret(),
            #[cfg(any(feature = "google", feature = "microsoft"))]
            nonce: None,
        })
    }

    async fn github_get<T: DeserializeOwned>(
        &self,
        http: &oauth2::reqwest::Client,
        access: &str,
        endpoint: &'static str,
    ) -> Result<T> {
        let response = http
            .get(self.endpoint(endpoint))
            .bearer_auth(access)
            .header(oauth2::http::header::ACCEPT, "application/vnd.github+json")
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        serde_json::from_slice(&transport::bounded_body(response, self.kind).await?)
            .map_err(|_| Error::Unavailable)
    }

    /// Do not follow redirects, retry, or expose the provider's response body.
    pub(in crate::auth) async fn github_exchange(
        &self,
        callback: &str,
        code: String,
        verifier: String,
        issuer: Option<String>,
        needs_contact: impl AsyncFnOnce(i64) -> Result<bool>,
    ) -> Result<Profile> {
        if issuer.as_deref().is_some_and(|url| url != ISSUER) || code.len() > 512 {
            return Err(self.kind.denied());
        }
        let http = transport::client()?;
        let token = self
            .client(callback)?
            .exchange_code(AuthorizationCode::new(code))
            .set_pkce_verifier(PkceCodeVerifier::new(verifier))
            .request_async(&|req| transport::token_request(http.clone(), req, self.kind))
            .await
            .map_err(|failure| match failure {
                oauth2::RequestTokenError::Request(error) => error,
                // A provider can send a normal OAuth denial as a 200 JSON
                // error document. Never propagate its body or description.
                oauth2::RequestTokenError::Parse(_, ref bytes)
                    if serde_json::from_slice::<serde_json::Value>(bytes)
                        .is_ok_and(|v| v["error"].is_string()) =>
                {
                    self.kind.denied()
                }
                oauth2::RequestTokenError::ServerResponse(_) => self.kind.denied(),
                _ => Error::Unavailable,
            })?;
        if token.token_type() != &BasicTokenType::Bearer || token.access_token().secret().is_empty()
        {
            return Err(self.kind.denied());
        }
        let access = token.access_token().secret();
        let user: GithubUser = self.github_get(&http, access, USER).await?;
        if user.id <= 0
            || user.login.is_empty()
            || user.login.len() > 100
            || !user
                .login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(self.kind.denied());
        }
        // An existing link needs only the authenticated numeric subject.
        // For signup, /user's public email need not be verified. A missing
        // grant or unavailable endpoint falls back to local collection.
        // https://docs.github.com/en/rest/users/emails#list-email-addresses-for-the-authenticated-user
        let contact = if needs_contact(user.id).await? {
            self.github_get(&http, access, EMAILS)
                .await
                .ok()
                .and_then(primary_email)
        } else {
            None
        };
        Ok(Profile {
            subject: Subject::Github(user.id),
            login: user.login,
            contact,
        })
    }
}
