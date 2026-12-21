//! Authorization code + PKCE for the built-in OpenID providers. Fetch
//! public keys only from the provider's fixed endpoint, never a token URL.
mod keys;
pub(super) use keys::KeyCache;
#[cfg(feature = "microsoft")]
mod microsoft;
#[cfg(feature = "microsoft")]
pub(super) use microsoft::canonical as valid_tenant;

use super::{Authorization, Contact, Kind, Profile, Provider, Subject, transport};
use crate::{Error, Result};
use openidconnect::{
    AccessTokenHash, AuthType, AuthUrl, AuthorizationCode, AuthorizationCodeHash, ClientId,
    ClientSecret, CsrfToken, EndpointNotSet, EndpointSet, IssuerUrl, Nonce, OAuth2TokenResponse,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RequestTokenError, Scope, TokenResponse,
    TokenUrl,
    core::{
        CoreAuthPrompt, CoreAuthenticationFlow, CoreClient, CoreIdTokenClaims, CoreJsonWebKeySet,
        CoreJwsSigningAlgorithm, CoreTokenType,
    },
};
use std::time::{SystemTime, UNIX_EPOCH};

const RS256: CoreJwsSigningAlgorithm = CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256;

type Client = CoreClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

struct Endpoints {
    issuer: String,
    authorize: String,
    token: String,
    keys: String,
}

fn endpoints(provider: &Provider) -> Result<Endpoints> {
    let urls = match provider.kind {
        // https://accounts.google.com/.well-known/openid-configuration
        #[cfg(feature = "google")]
        Kind::Google => Endpoints {
            issuer: "https://accounts.google.com".into(),
            authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            keys: "https://www.googleapis.com/oauth2/v3/certs".into(),
        },
        #[cfg(feature = "microsoft")]
        Kind::Microsoft => microsoft::endpoints(provider.tenant.as_deref())?,
        #[cfg(feature = "github")]
        Kind::Github => return Err(Error::Forbidden),
    };
    #[cfg(test)]
    if let Some(local) = &provider.local {
        return Ok(Endpoints {
            token: format!("{local}/token"),
            keys: format!("{local}/keys"),
            ..urls
        });
    }
    Ok(urls)
}

fn client(provider: &Provider, urls: &Endpoints, callback: &str) -> Result<Client> {
    Ok(CoreClient::new(
        ClientId::new(provider.client_id.clone()),
        IssuerUrl::new(urls.issuer.clone()).map_err(|_| Error::Internal)?,
        CoreJsonWebKeySet::new(Vec::new()),
    )
    .set_client_secret(ClientSecret::new(provider.secret.clone()))
    .set_auth_type(AuthType::RequestBody)
    .set_auth_uri(AuthUrl::new(urls.authorize.clone()).map_err(|_| Error::Internal)?)
    .set_token_uri(TokenUrl::new(urls.token.clone()).map_err(|_| Error::Internal)?)
    .set_redirect_uri(RedirectUrl::new(callback.to_owned()).map_err(|_| Error::Internal)?))
}

pub(super) fn authorize(provider: &Provider, callback: &str) -> Result<Authorization> {
    let urls = endpoints(provider)?;
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    // CoreClient always requests openid. No offline access or API scopes.
    let (url, state, nonce) = client(provider, &urls, callback)?
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            || CsrfToken::new_random_len(32),
            || Nonce::new_random_len(32),
        )
        .set_pkce_challenge(challenge)
        .add_scope(Scope::new("profile".into()))
        .add_scope(Scope::new("email".into()))
        .add_prompt(CoreAuthPrompt::SelectAccount)
        .url();
    Ok(Authorization {
        url: url.into(),
        state: state.into_secret(),
        verifier: verifier.into_secret(),
        nonce: Some(nonce.into_secret()),
    })
}

pub(super) async fn exchange(
    provider: &Provider,
    callback: &str,
    code: String,
    verifier: String,
    nonce: String,
    issuer: Option<String>,
) -> Result<Profile> {
    let urls = endpoints(provider)?;
    let kind = provider.kind;
    let denied = || kind.denied();
    // Only the canonical HTTPS issuer from Google's OIDC discovery document
    // is accepted. Legacy bare-host issuer strings are not OIDC issuer URLs.
    let wrong_issuer = issuer.as_deref().is_some_and(|iss| match kind {
        #[cfg(feature = "microsoft")]
        Kind::Microsoft => !microsoft::accepts_issuer(provider.tenant.as_deref(), iss),
        #[cfg(any(feature = "google", feature = "github"))]
        _ => iss != urls.issuer,
    });
    if nonce.is_empty() || wrong_issuer {
        return Err(denied());
    }
    let http = transport::client()?;
    let code = AuthorizationCode::new(code);
    let response = client(provider, &urls, callback)?
        .exchange_code(code.clone())
        .set_pkce_verifier(PkceCodeVerifier::new(verifier))
        .request_async(&|request| transport::token_request(http.clone(), request, kind))
        .await
        .map_err(|e| match e {
            RequestTokenError::Request(error) => error,
            RequestTokenError::ServerResponse(_) | RequestTokenError::Parse(..) => denied(),
            _ => Error::Unavailable,
        })?;
    let token = response.id_token().ok_or_else(denied)?;
    if token.signing_alg().map_err(|_| denied())? != &RS256
        || response.token_type() != &CoreTokenType::Bearer
        || response.access_token().secret().is_empty()
    {
        return Err(denied());
    }
    let authority = urls.issuer;
    #[cfg(feature = "microsoft")]
    let candidate = microsoft::Candidate::select(provider, token)?;
    #[cfg(feature = "microsoft")]
    let authority = candidate
        .as_ref()
        .map_or(authority, microsoft::Candidate::issuer);
    let expected = IssuerUrl::new(authority).map_err(|_| Error::Internal)?;
    let verifier = provider
        .keys
        .verifier(&http, provider, &urls.keys, &expected, token)
        .await?;
    // The SDK verifies the signature, exact issuer, audience, exp and nonce.
    // It deliberately leaves azp validation to the relying party.
    let claims = token
        .claims(&verifier, &Nonce::new(nonce))
        .map_err(|_| denied())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Internal)?
        .as_secs() as i64;
    #[cfg(feature = "microsoft")]
    if let Some(tenant) = candidate {
        tenant.validate(claims.issuer(), now)?;
    }
    let sub = claims.subject().as_str();
    if issuer
        .as_deref()
        .is_some_and(|iss| iss != claims.issuer().as_str())
        || claims.audiences().len() != 1
        || claims
            .authorized_party()
            .is_some_and(|azp| azp.as_str() != provider.client_id)
        || claims.issue_time().timestamp() > now
        || claims.issue_time() >= claims.expiration()
        || sub.is_empty()
        || sub.len() > 255
        || !sub.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(denied());
    }
    let key = token.signing_key(&verifier).map_err(|_| denied())?;
    if let Some(hash) = claims.access_token_hash()
        && &AccessTokenHash::from_token(response.access_token(), &RS256, key)
            .map_err(|_| denied())?
            != hash
    {
        return Err(denied());
    }
    if let Some(hash) = claims.code_hash()
        && &AuthorizationCodeHash::from_code(&code, &RS256, key).map_err(|_| denied())? != hash
    {
        return Err(denied());
    }
    Ok(Profile {
        subject: Subject::Oidc {
            issuer: claims.issuer().to_string(),
            sub: sub.into(),
        },
        login: display(claims),
        // In particular, Microsoft preferred_username is a display value.
        // Only an actual email claim can prefill local verification.
        contact: claims.email().map(|address| {
            let address = address.as_str();
            #[cfg(feature = "google")]
            let authoritative = kind == Kind::Google && google_authority(token, address);
            #[cfg(not(feature = "google"))]
            let authoritative = false;
            Contact {
                address: address.to_owned(),
                authoritative,
            }
        }),
    })
}

// The SDK's CoreIdTokenClaims omits hd. Read it only from the exact token
// that passed signature, issuer, audience, nonce and hash checks above.
// https://developers.google.com/identity/gsi/web/guides/verify-google-id-token
#[cfg(feature = "google")]
fn google_authority(token: &openidconnect::core::CoreIdToken, address: &str) -> bool {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    #[derive(serde::Deserialize)]
    struct GoogleMailbox {
        email: String,
        email_verified: bool,
        hd: Option<String>,
    }

    let compact = token.to_string();
    let Some(proof) = compact
        .split('.')
        .nth(1)
        .and_then(|payload| URL_SAFE_NO_PAD.decode(payload).ok())
        .and_then(|bytes| serde_json::from_slice::<GoogleMailbox>(&bytes).ok())
    else {
        return false;
    };
    let Some((_, domain)) = address.split_once('@') else {
        return false;
    };
    proof.email == address
        && proof.email_verified
        && address.trim() == address
        && crate::auth::email::canonical(address).is_ok()
        // Workspace aliases outside the signed domain use local verification.
        && (domain.eq_ignore_ascii_case("gmail.com")
            || proof.hd.is_some_and(|hd| hd.eq_ignore_ascii_case(domain)))
}

// Only a label for the confirmation screen. Neither e-mail nor a name
// participates in a subject lookup or a local credential change.
fn display(claims: &CoreIdTokenClaims) -> String {
    let email = claims
        .email()
        .filter(|_| claims.email_verified() == Some(true));
    [
        email.map(|value| value.as_str()),
        claims.preferred_username().map(|value| value.as_str()),
        claims
            .name()
            .and_then(|value| value.get(None))
            .map(|value| value.as_str()),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|label| {
        !label.is_empty()
            && label.len() <= 255
            && !label.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
    })
    .unwrap_or_else(|| claims.subject().as_str())
    .to_owned()
}
