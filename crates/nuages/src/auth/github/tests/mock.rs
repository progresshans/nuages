//! A loopback OAuth server. Exercise the real request encoding, provider
//! responses and bearer profile lookup without credentials or Internet I/O.
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering::SeqCst},
    },
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::Redirect,
    routing::{get, post},
};
use oauth2::{PkceCodeChallenge, PkceCodeVerifier, reqwest};
use serde_json::{Value, json};
use tokio::{net::TcpListener, task::JoinHandle};

use super::{Accounts, CALLBACK, Error, ORIGIN, Result, token};
use crate::input;

struct GitHub {
    secret: String,
    access: String,
    codes: Mutex<HashMap<String, (String, bool)>>,
    exchanges: AtomicUsize,
    expect_email_scope: AtomicBool,
    email_requests: AtomicUsize,
    emails: Mutex<Option<Value>>,
    subject: AtomicI64,
    profile_failure: AtomicUsize,
}

async fn authorize(State(server): State<Arc<GitHub>>, uri: Uri) -> Redirect {
    let args = input::encoded(uri.query().unwrap().as_bytes(), None).unwrap();
    assert_eq!(args["response_type"], "code");
    assert_eq!(args["client_id"], "test-app");
    assert_eq!(args["redirect_uri"], format!("{ORIGIN}{CALLBACK}"));
    assert_eq!(args["code_challenge_method"], "S256");
    assert!(!args.contains_key("client_secret") && !args.contains_key("code_verifier"));
    let email = server.expect_email_scope.load(SeqCst);
    if email {
        assert_eq!(args["scope"], "user:email");
    } else {
        assert!(!args.contains_key("scope"));
    }
    let challenge = args["code_challenge"].as_str().unwrap();
    let state = args["state"].as_str().unwrap();
    let code = token().unwrap();
    server
        .codes
        .lock()
        .unwrap()
        .insert(code.clone(), (challenge.into(), email));
    Redirect::to(&format!("{ORIGIN}{CALLBACK}?state={state}&code={code}"))
}

async fn exchange(State(server): State<Arc<GitHub>>, body: Bytes) -> Json<Value> {
    server.exchanges.fetch_add(1, SeqCst);
    let args = input::encoded(&body, None).unwrap();
    assert_eq!(args["grant_type"], "authorization_code");
    assert_eq!(args["redirect_uri"], format!("{ORIGIN}{CALLBACK}"));
    assert_eq!(args["client_id"], "test-app");
    assert!(args["client_secret"] == server.secret);
    let verifier = PkceCodeVerifier::new(args["code_verifier"].as_str().unwrap().into());
    let challenge = PkceCodeChallenge::from_code_verifier_sha256(&verifier);
    let code = args["code"].as_str().unwrap();
    let saved = server.codes.lock().unwrap().remove(code);
    let Some((_, email)) = saved.filter(|(expected, _)| expected == challenge.as_str()) else {
        return Json(json!({"error":"bad_verification_code","error_description":"untrusted"}));
    };
    let scope = if email { "user:email" } else { "" };
    Json(json!({"access_token":server.access,"token_type":"bearer","scope":scope}))
}

async fn emails(
    State(server): State<Arc<GitHub>>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    server.email_requests.fetch_add(1, SeqCst);
    assert!(headers["authorization"] == format!("Bearer {}", server.access));
    match server.emails.lock().unwrap().clone() {
        Some(entries) => (StatusCode::OK, Json(entries)),
        None => (StatusCode::FORBIDDEN, Json(json!({"message":"private"}))),
    }
}

async fn user(
    State(server): State<Arc<GitHub>>,
    headers: HeaderMap,
) -> impl axum::response::IntoResponse {
    if server.profile_failure.load(SeqCst) > 0 {
        return (
            StatusCode::BAD_GATEWAY,
            Json(json!({"detail":"sensitive-upstream"})),
        );
    }
    assert!(headers["authorization"] == format!("Bearer {}", server.access));
    (
        StatusCode::OK,
        Json(json!({
            "id":server.subject.load(SeqCst),
            "login":"Octo",
            "email":"owner@example.test"
        })),
    )
}

pub(super) struct Mock {
    state: Arc<GitHub>,
    base: String,
    task: JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Mock {
    pub(super) async fn new() -> Result<Self> {
        let state = Arc::new(GitHub {
            secret: token()?,
            access: token()?,
            codes: Mutex::new(HashMap::new()),
            exchanges: AtomicUsize::new(0),
            expect_email_scope: AtomicBool::new(false),
            email_requests: AtomicUsize::new(0),
            emails: Mutex::new(None),
            profile_failure: AtomicUsize::new(0),
            subject: AtomicI64::new(319),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let router = Router::new()
            .route("/authorize", get(authorize))
            .route("/token", post(exchange))
            .route("/user", get(user))
            .route("/user/emails", get(emails))
            .with_state(state.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Ok(Self { state, base, task })
    }

    pub(super) fn accounts(&self) -> Accounts {
        self.enable(Accounts::username())
    }

    pub(super) fn enable(&self, accounts: Accounts) -> Accounts {
        accounts
            .github("test-app", self.state.secret.clone())
            .social_test_origin(crate::auth::social::Kind::Github, self.base.clone())
    }

    pub(super) fn expect_email_scope(&self, requested: bool) {
        self.state.expect_email_scope.store(requested, SeqCst);
    }

    pub(super) fn email_response(&self, entries: Option<Value>) {
        *self.state.emails.lock().unwrap() = entries;
    }

    pub(super) fn email_requests(&self) -> usize {
        self.state.email_requests.load(SeqCst)
    }

    pub(super) fn exchanges(&self) -> usize {
        self.state.exchanges.load(SeqCst)
    }

    pub(super) fn fail_profile(&self) {
        self.state.profile_failure.store(1, SeqCst);
    }
    pub(super) async fn shutdown(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }

    pub(super) fn subject(&self, id: i64) {
        self.state.subject.store(id, SeqCst);
    }

    pub(super) async fn approve(&self, url: &str) -> Result<String> {
        assert!(url.starts_with(&format!("{}/authorize?", self.base)));
        assert!(!url.contains(&self.state.secret));
        let response = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Internal)?
            .get(url)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let location = response.headers()["location"].to_str().unwrap();
        Ok(location.strip_prefix(ORIGIN).unwrap().to_owned())
    }
}
