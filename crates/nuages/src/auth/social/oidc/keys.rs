//! A cache belongs to one provider registration and its clones. Never use
//! expired keys on a transport failure or cache a verification decision.
use super::{Error, Provider, RS256, Result, transport};
use openidconnect::{
    ClientId, IssuerUrl, JsonWebKey, SignatureVerificationError,
    core::{
        CoreIdToken, CoreIdTokenVerifier, CoreJsonWebKey, CoreJsonWebKeySet, CoreJsonWebKeyUse,
    },
    http::{HeaderMap, header},
    reqwest,
};
use serde::Deserialize;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Default, Clone)]
pub(in crate::auth::social) struct KeyCache(Arc<Mutex<Option<Cached>>>);

struct Cached {
    url: String,
    expires: Instant,
    keys: Keys,
}

#[derive(Deserialize)]
struct Keys {
    keys: Vec<SigningKey>,
}

#[derive(Deserialize)]
struct SigningKey {
    #[serde(flatten)]
    jwk: CoreJsonWebKey,
    key_ops: Option<Vec<String>>,
    #[cfg(feature = "microsoft")]
    issuer: Option<String>,
}

impl Keys {
    fn verifier(&self, provider: &Provider, issuer: &IssuerUrl) -> CoreIdTokenVerifier<'static> {
        let keys = self
            .keys
            .iter()
            .filter(|key| {
                #[cfg(feature = "microsoft")]
                if matches!(provider.kind, super::Kind::Microsoft)
                    && !super::microsoft::allows_key(key.issuer.as_deref(), issuer)
                {
                    return false;
                }
                key.jwk.key_id().is_some_and(|id| !id.is_empty())
                    && key.jwk.key_use() == Some(&CoreJsonWebKeyUse::Signature)
                    && key
                        .key_ops
                        .as_ref()
                        .is_none_or(|ops| ops.iter().any(|op| op == "verify"))
            })
            .map(|key| key.jwk.clone())
            .collect();
        // Do not provide the OAuth client secret to the signature verifier.
        CoreIdTokenVerifier::new_public_client(
            ClientId::new(provider.client_id.clone()),
            issuer.clone(),
            CoreJsonWebKeySet::new(keys),
        )
        .set_allowed_algs([RS256])
    }
}

impl KeyCache {
    pub(super) async fn verifier(
        &self,
        client: &reqwest::Client,
        provider: &Provider,
        url: &str,
        issuer: &IssuerUrl,
        token: &CoreIdToken,
    ) -> Result<CoreIdTokenVerifier<'static>> {
        // Serialize refreshes. Replies carrying a new kid can rotate the
        // set immediately. No retry for an invalid signature or claims.
        let mut cache = self.0.lock().await;
        if let Some(current) = cache.as_ref()
            && current.url == url
            && Instant::now() < current.expires
        {
            let verifier = current.keys.verifier(provider, issuer);
            match token.signing_key(&verifier) {
                Ok(_) => return Ok(verifier),
                Err(SignatureVerificationError::NoMatchingKey) => {}
                Err(_) => return Err(provider.kind.denied()),
            }
        }
        let response = client
            .get(url)
            .header(header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let until = Instant::now() + lifetime(response.headers());
        let body = transport::bounded_body(response, provider.kind).await?;
        let keys: Keys = serde_json::from_slice(&body).map_err(|_| Error::Unavailable)?;
        if keys.keys.is_empty() {
            return Err(Error::Unavailable);
        }
        let verifier = keys.verifier(provider, issuer);
        *cache = (until > Instant::now()).then(|| Cached {
            url: url.to_owned(),
            expires: until,
            keys,
        });
        Ok(verifier)
    }
}

// Refresh at least hourly on use. A shorter provider lifetime wins.
fn lifetime(headers: &HeaderMap) -> Duration {
    const HOUR: u64 = 3600;
    let mut seconds = None;
    for value in headers.get_all(header::CACHE_CONTROL) {
        let Ok(value) = value.to_str() else {
            return Duration::ZERO;
        };
        for part in value.split(',') {
            let (name, raw) = part.split_once('=').unwrap_or((part, ""));
            match name.trim().to_ascii_lowercase().as_str() {
                "no-cache" | "no-store" => return Duration::ZERO,
                "max-age" => {
                    let Ok(max) = raw.trim().trim_matches('"').parse::<u64>() else {
                        return Duration::ZERO;
                    };
                    if seconds.replace(max).is_some() {
                        return Duration::ZERO;
                    }
                }
                _ => {}
            }
        }
    }
    let age = headers.get(header::AGE).map_or(0, |age| {
        age.to_str()
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(u64::MAX)
    });
    Duration::from_secs(seconds.unwrap_or(HOUR).saturating_sub(age).min(HOUR))
}

#[cfg(test)]
#[test]
fn key_lifetime_honors_age_and_non_cacheable_responses() {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CACHE_CONTROL,
        "public, max-age=7200".parse().unwrap(),
    );
    assert_eq!(lifetime(&headers).as_secs(), 3600);
    headers.insert(header::AGE, "7199".parse().unwrap());
    assert_eq!(lifetime(&headers).as_secs(), 1);
    headers.append(header::CACHE_CONTROL, "no-store".parse().unwrap());
    assert_eq!(lifetime(&headers), Duration::ZERO);
}
