//! The browser inspects the production authorization URL without visiting
//! it. Nuages exchanges the one-use code and retrieves keys over loopback.
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    routing::{get, post},
};
use openidconnect::{
    AccessToken, AdditionalClaims, AuthorizationCode, IdToken, JsonWebKeyId, PkceCodeChallenge,
    PkceCodeVerifier, PrivateSigningKey,
    core::{
        CoreGenderClaim, CoreJsonWebKeySet, CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey,
    },
};
use rsa::{Generate, PrivateKey as TestKey, pkcs1::EncodeRsaPrivateKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};

use super::{Accounts, CLIENT, DISPLAY, ORIGIN, Provider, Result, token};
use crate::input;

// Generate two keys per process. The second can sign under an existing
// kid (bad signature) or its own new kid (legitimate rotation).
struct SigningKey {
    with_initial_id: CoreRsaPrivateSigningKey,
    with_next_id: CoreRsaPrivateSigningKey,
}

fn signing_key() -> SigningKey {
    let private = TestKey::generate();
    let pem = private.to_pkcs1_pem(Default::default()).unwrap();
    let tagged = |id: &str| {
        CoreRsaPrivateSigningKey::from_pem(&pem, Some(JsonWebKeyId::new(id.into()))).unwrap()
    };
    SigningKey {
        with_initial_id: tagged("fixture"),
        with_next_id: tagged("next"),
    }
}
static SIGNER: LazyLock<SigningKey> = LazyLock::new(signing_key);
static OTHER: LazyLock<SigningKey> = LazyLock::new(signing_key);

#[derive(Debug, Deserialize, Serialize)]
struct ProviderClaims {
    #[serde(skip_serializing_if = "Option::is_none")]
    hd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ver: Option<String>,
}
impl AdditionalClaims for ProviderClaims {}

type SignedToken = IdToken<
    ProviderClaims,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJwsSigningAlgorithm,
>;

pub(super) enum Reply {
    Valid,
    BrowserReturn,
    Claims(Value),
    UnpublishedKey,
    MissingIdToken,
    OtherAccessToken,
    OtherCode,
}

struct Grant {
    challenge: String,
    response: Value,
}

struct Server {
    callback: String,
    secret: String,
    grants: Mutex<HashMap<String, Grant>>,
    exchanges: AtomicUsize,
    keys: Mutex<Value>,
    key_requests: AtomicUsize,
}

async fn exchange(State(server): State<Arc<Server>>, body: Bytes) -> Json<Value> {
    server.exchanges.fetch_add(1, Ordering::SeqCst);
    let form = input::encoded(&body, None).unwrap();
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["redirect_uri"], server.callback);
    assert_eq!(form["client_id"], CLIENT);
    assert!(form["client_secret"] == server.secret);
    let code = form["code"].as_str().unwrap();
    let verifier = PkceCodeVerifier::new(form["code_verifier"].as_str().unwrap().into());
    let challenge = PkceCodeChallenge::from_code_verifier_sha256(&verifier);
    let grant = server.grants.lock().unwrap().remove(code);
    match grant {
        Some(grant) if grant.challenge == challenge.as_str() => Json(grant.response),
        _ => Json(json!({"error":"invalid_grant"})),
    }
}

pub(super) struct Mock {
    pub provider: Provider,
    signer: &'static CoreRsaPrivateSigningKey,
    server: Arc<Server>,
    base: String,
    task: JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Mock {
    fn jwks(provider: Provider, signer: &CoreRsaPrivateSigningKey) -> Result<Value> {
        let jwks = CoreJsonWebKeySet::new(vec![signer.as_verification_key()]);
        let mut keys = serde_json::to_value(jwks)?;
        if let Some(issuer) = provider.key_issuer {
            keys["keys"][0]["issuer"] = json!(issuer);
        }
        if provider.tenant.is_none() {
            keys["keys"][0]["alg"] = json!("RS256");
        }
        Ok(keys)
    }

    pub async fn new(provider: Provider) -> Result<Self> {
        let signer = &SIGNER.with_initial_id;
        let server = Arc::new(Server {
            callback: format!("{ORIGIN}/auth/{}/callback/", provider.slug),
            secret: token()?,
            grants: Mutex::default(),
            exchanges: AtomicUsize::new(0),
            keys: Mutex::new(Self::jwks(provider, signer)?),
            key_requests: AtomicUsize::new(0),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let router = Router::new()
            .route("/token", post(exchange))
            .route(
                "/keys",
                get(|State(server): State<Arc<Server>>| async move {
                    server.key_requests.fetch_add(1, Ordering::SeqCst);
                    let keys = server.keys.lock().unwrap().clone();
                    (
                        [(axum::http::header::CACHE_CONTROL, "public, max-age=600")],
                        Json(keys),
                    )
                }),
            )
            .with_state(server.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Ok(Self {
            provider,
            signer,
            server,
            base,
            task,
        })
    }

    pub fn enable(&self, accounts: Accounts) -> Accounts {
        (self.provider.configure)(accounts, self.server.secret.clone(), self.base.clone())
    }

    pub fn exchanges(&self) -> usize {
        self.server.exchanges.load(Ordering::SeqCst)
    }

    pub fn key_requests(&self) -> usize {
        self.server.key_requests.load(Ordering::SeqCst)
    }

    pub fn rotate(&mut self) -> Result<()> {
        self.signer = &OTHER.with_next_id;
        *self.server.keys.lock().unwrap() = Self::jwks(self.provider, self.signer)?;
        Ok(())
    }

    pub fn approve(&self, url: &str, reply: Reply) -> Result<String> {
        let (endpoint, query) = url.split_once('?').unwrap();
        assert_eq!(endpoint, self.provider.authorization);
        let params = input::encoded(query.as_bytes(), None)?;
        assert_eq!(params["response_type"], "code");
        assert_eq!(params["client_id"], CLIENT);
        assert_eq!(params["redirect_uri"], self.server.callback);
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["prompt"], "select_account");
        let mut scopes: Vec<_> = params["scope"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .collect();
        scopes.sort_unstable();
        assert_eq!(scopes, ["email", "openid", "profile"]);
        assert!(!params.contains_key("client_secret") && !params.contains_key("code_verifier"));
        let state = params["state"].as_str().unwrap();
        let nonce = params["nonce"].as_str().unwrap();
        assert!(!state.is_empty() && !nonce.is_empty() && state != nonce);
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss":self.provider.issuer, "sub":"fixture-subject", "aud":CLIENT,
            "iat":now, "exp":now+300, "nonce":nonce,
            "email":DISPLAY, "email_verified":true, "name":"Festival guest"
        });
        if let Some(tenant) = self.provider.tenant {
            claims["tid"] = json!(tenant);
            claims["ver"] = json!("2.0");
            claims["preferred_username"] = json!(DISPLAY);
            claims.as_object_mut().unwrap().remove("email_verified");
        }
        let access = token()?;
        let browser = matches!(reply, Reply::BrowserReturn);
        // Exercise an opaque 2 KiB Microsoft code end to end, including
        // the SDK's c_hash and the exact code presented to the token endpoint.
        let code = if browser && self.provider.tenant.is_some() {
            token()?.repeat(32)
        } else {
            token()?
        };
        let mut bound_access = access.clone();
        let mut bound_code = code.clone();
        let mut signer = Some(self.signer);
        match reply {
            Reply::Valid | Reply::BrowserReturn => {}
            Reply::UnpublishedKey => signer = Some(&OTHER.with_initial_id),
            Reply::MissingIdToken => signer = None,
            Reply::OtherAccessToken => {
                bound_access = token()?;
            }
            Reply::OtherCode => {
                bound_code = token()?;
            }
            Reply::Claims(changes) => {
                for (key, value) in changes.as_object().unwrap() {
                    if value.is_null() {
                        claims.as_object_mut().unwrap().remove(key);
                    } else {
                        claims[key] = value.clone();
                    }
                }
            }
        };
        let mut response = json!({"token_type":"Bearer","access_token":access,"expires_in":300});
        if let Some(signer) = signer {
            let id_token = SignedToken::new(
                serde_json::from_value(claims)?,
                signer,
                CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
                Some(&AccessToken::new(bound_access)),
                Some(&AuthorizationCode::new(bound_code)),
            )
            .unwrap();
            response["id_token"] = serde_json::to_value(id_token)?;
        }
        self.server.grants.lock().unwrap().insert(
            code.clone(),
            Grant {
                challenge: params["code_challenge"].as_str().unwrap().to_owned(),
                response,
            },
        );
        let mut query = form_urlencoded::Serializer::new(String::new());
        query.append_pair("state", state).append_pair("code", &code);
        if browser {
            if self.provider.tenant.is_some() {
                query.append_pair("session_state", "00000000-0000-4000-8000-000000000004");
            } else {
                query
                    .append_pair("iss", self.provider.issuer)
                    .append_pair("scope", "openid email profile https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile")
                    .append_pair("authuser", "0")
                    .append_pair("prompt", "consent")
                    .append_pair("hd", "example.test");
            }
        }
        Ok(format!(
            "/auth/{}/callback/?{}",
            self.provider.slug,
            query.finish()
        ))
    }
}
