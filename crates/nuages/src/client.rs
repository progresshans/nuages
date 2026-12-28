//! Single-origin test browser. Each client owns its cookies while clones of
//! the application's router share the real middleware, handlers and storage.
//! Responses are buffered for assertions. Redirects are never followed.

use std::{collections::BTreeMap, fmt};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    http::{HeaderMap, HeaderValue, Request, Uri, header},
};
use serde_json::Value;
use tower::ServiceExt;

use crate::{Error, Result, auth};

/// Clone a browser to exercise concurrent requests from the same session.
/// Each copy starts with the same cookies and CSRF value. Subsequent cookie
/// changes apply only to the client that received the response.
#[derive(Clone)]
pub struct Client {
    router: Router,
    origin: String,
    cookies: BTreeMap<String, String>,
    csrf: Option<String>,
}

pub struct TestResponse {
    status: u16,
    headers: HeaderMap,
    body: Bytes,
}

impl fmt::Debug for TestResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestResponse")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl TestResponse {
    pub fn status(&self) -> u16 {
        self.status
    }

    #[track_caller]
    pub fn expect_status(self, expected: u16) -> Self {
        assert_eq!(self.status, expected, "unexpected HTTP status");
        self
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.body
    }

    pub fn text(&self) -> Result<&str> {
        std::str::from_utf8(&self.body).map_err(|_| Error::Invalid("non-UTF-8 response"))
    }

    pub fn json(&self) -> Result<Value> {
        Ok(crate::JsonDocument::from_slice(&self.body)?.into_value())
    }
}

impl Client {
    pub(crate) fn new(router: Router, origin: &str) -> Self {
        Self {
            router,
            origin: origin.into(),
            cookies: BTreeMap::new(),
            csrf: None,
        }
    }

    pub async fn get(&mut self, path: &str) -> Result<TestResponse> {
        self.raw("GET", path, &[], &[]).await
    }

    /// Read the browser token from a real session response. Never derive it
    /// from an internal session or repeat a rejected write automatically.
    pub async fn csrf(&mut self) -> Result<String> {
        if let Some(token) = &self.csrf {
            return Ok(token.clone());
        }
        let response = self.get("/api/session/").await?;
        if response.status != 200 {
            return Err(Error::Csrf);
        }
        let token = response.json()?["csrf"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or(Error::Csrf)?
            .to_owned();
        self.csrf = Some(token.clone());
        Ok(token)
    }

    pub async fn post_form(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<TestResponse> {
        let csrf = self.csrf().await?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("csrf", &csrf)
            .extend_pairs(fields.iter().copied())
            .finish();
        self.send(
            "POST",
            path,
            &[("content-type", "application/x-www-form-urlencoded")],
            body.into_bytes(),
            true,
        )
        .await
    }

    pub async fn post_json(&mut self, path: &str, body: Value) -> Result<TestResponse> {
        self.json("POST", path, body).await
    }

    pub async fn patch_json(&mut self, path: &str, body: Value) -> Result<TestResponse> {
        self.json("PATCH", path, body).await
    }

    /// Send a complete JSON replacement to a declared PUT operation.
    pub async fn put_json(&mut self, path: &str, body: Value) -> Result<TestResponse> {
        self.json("PUT", path, body).await
    }

    async fn json(&mut self, method: &str, path: &str, body: Value) -> Result<TestResponse> {
        let csrf = self.csrf().await?;
        self.send(
            method,
            path,
            &[
                ("content-type", "application/json"),
                ("x-csrf-token", &csrf),
            ],
            serde_json::to_vec(&body)?,
            true,
        )
        .await
    }

    /// Include the expected version in the path's query string.
    pub async fn delete(&mut self, path: &str) -> Result<TestResponse> {
        let csrf = self.csrf().await?;
        self.send("DELETE", path, &[("x-csrf-token", &csrf)], Vec::new(), true)
            .await
    }

    pub async fn upload(
        &mut self,
        path: &str,
        version: i64,
        bytes: &[u8],
        mime: &str,
    ) -> Result<TestResponse> {
        HeaderValue::from_str(mime).map_err(|_| Error::Invalid("file content type"))?;
        let csrf = self.csrf().await?;
        let boundary = format!("nuages-{:032x}", rand::random::<u128>());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"version\"\r\n\r\n{version}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cover\"\r\n\
             Content-Type: {mime}\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        self.send(
            "POST",
            path,
            &[("content-type", &content_type), ("x-csrf-token", &csrf)],
            body,
            true,
        )
        .await
    }

    /// Submit named document slots with an expected revision. Repeat a
    /// slot name for multiple files. Each tuple holds slot, filename, bytes.
    #[cfg(feature = "files")]
    pub async fn upload_files(
        &mut self,
        path: &str,
        version: i64,
        files: &[(&str, &str, &[u8])],
    ) -> Result<TestResponse> {
        let csrf = self.csrf().await?;
        let boundary = format!("nuages-{:032x}", rand::random::<u128>());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"version\"\r\n\r\n{version}\r\n"
        )
        .into_bytes();
        for (slot, name, bytes) in files {
            if [slot, name].iter().any(|s| s.contains(['\r', '\n', '"'])) {
                return Err(Error::Invalid("multipart field"));
            }
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{slot}\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
            body.extend_from_slice(bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        self.send(
            "POST",
            path,
            &[("content-type", &content_type), ("x-csrf-token", &csrf)],
            body,
            true,
        )
        .await
    }

    /// Send the supplied request without adding an Origin or CSRF token.
    /// Explicit Host and Cookie headers take precedence over the defaults.
    pub async fn raw(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<TestResponse> {
        self.send(method, path, headers, body.to_vec(), false).await
    }

    async fn send(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
        add_origin: bool,
    ) -> Result<TestResponse> {
        let origin: Uri = self.origin.parse().map_err(|_| Error::Invalid("origin"))?;
        let host = origin.authority().ok_or(Error::Invalid("host"))?;
        let supplied = |name: &str| {
            headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case(name))
        };
        let mut request = Request::builder().method(method).uri(path);
        if !supplied("host") {
            request = request.header(header::HOST, host.as_str());
        }
        if !self.cookies.is_empty() && !supplied("cookie") {
            let jar = self
                .cookies
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join("; ");
            request = request.header(header::COOKIE, jar);
        }
        if add_origin {
            request = request.header(header::ORIGIN, &self.origin);
        }
        if !body.is_empty() && !supplied("content-length") {
            request = request.header(header::CONTENT_LENGTH, body.len());
        }
        for &(key, value) in headers {
            request = request.header(key, value);
        }
        let request = request
            .body(Body::from(body))
            .map_err(|_| Error::Invalid("test request"))?;
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .unwrap_or_else(|never| match never {});
        let (parts, body) = response.into_parts();
        self.store_cookies(&parts.headers)?;
        Ok(TestResponse {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: to_bytes(body, usize::MAX)
                .await
                .map_err(|_| Error::Internal)?,
        })
    }

    // Nuages emits root-scoped host cookies and uses Max-Age=0 to clear them.
    // A language switch alone must not invalidate the browser's CSRF token.
    fn store_cookies(&mut self, headers: &HeaderMap) -> Result<()> {
        for header in headers.get_all(header::SET_COOKIE) {
            let mut parts = header
                .to_str()
                .map_err(|_| Error::Invalid("cookie"))?
                .split(';');
            let (name, value) = parts
                .next()
                .and_then(|v| v.split_once('='))
                .ok_or(Error::Invalid("cookie"))?;
            if !self.origin.starts_with("https://")
                && parts
                    .clone()
                    .any(|p| p.trim().eq_ignore_ascii_case("secure"))
            {
                continue;
            }
            let clear =
                value.is_empty() || parts.any(|p| p.trim().eq_ignore_ascii_case("Max-Age=0"));
            let next = (!clear).then_some(value);
            if (name == auth::cookie_name(false) || name == auth::cookie_name(true))
                && self.cookies.get(name).map(String::as_str) != next
            {
                self.csrf = None;
            }
            if clear {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.into(), value.into());
            }
        }
        Ok(())
    }
}

/// A new username account in the running test application's database.
/// Creating a fixture is a real write, and login sends a real request.
/// The generated password is never exposed through Debug or serialization.
pub struct TestUser<'app> {
    app: &'app crate::Application,
    id: i64,
    public_id: crate::ObjectId,
    username: String,
    password: String,
}

impl crate::Application {
    /// Create a basic account for use in an isolated test database. No
    /// credentials, groups or permissions from existing accounts are reused.
    /// Email-only and multifactor scenarios should exercise their own flows.
    pub async fn test_user(&self, username: &str) -> Result<TestUser<'_>> {
        self.fixture_user(username, None).await
    }

    /// Create a new staff account with direct grants for one mounted model
    /// in an isolated test database. Nonempty grants must include
    /// [crate::Permission::View]. No shared group or existing user is changed.
    /// Account creation, promotion, grants and their audit entries commit
    /// together. Login and organization membership remain explicit.
    pub async fn test_staff<M: crate::Policy>(
        &self,
        username: &str,
        grants: &[crate::Permission],
    ) -> Result<TestUser<'_>> {
        self.test_staff_for::<M, ()>(username, grants).await
    }

    /// Create a test staff account using the host's mounted policy for a
    /// shared model. Check the policy before creating the account.
    pub async fn test_staff_for<M: crate::Policy<Site>, Site: 'static>(
        &self,
        username: &str,
        grants: &[crate::Permission],
    ) -> Result<TestUser<'_>> {
        self.auth()?.check_staff_policy::<M, Site>()?;
        self.fixture_user(username, Some((M::NAME, grants))).await
    }

    async fn fixture_user(
        &self,
        username: &str,
        staff: Option<(&str, &[crate::Permission])>,
    ) -> Result<TestUser<'_>> {
        let auth = self.auth()?;
        if auth.config().email_login() {
            return Err(Error::Invalid(if staff.is_some() {
                "test_staff requires username login"
            } else {
                "test_user requires username login"
            }));
        }
        let mut password = crate::UuidKey::<()>::new_v4()?.to_string();
        let minimum = auth.config().minimum_password_chars();
        password
            .try_reserve(minimum.saturating_sub(password.len()))
            .map_err(|_| Error::Invalid("test password length"))?;
        while password.len() < minimum {
            password.push_str(&crate::UuidKey::<()>::new_v4()?.to_string());
        }
        let (id, public_id) = if let Some((model, grants)) = staff {
            auth.create_test_staff(username, &password, model, grants)
                .await?
        } else {
            let actor = auth.create_user(username, &password).await?;
            (actor.id, actor.public_id())
        };
        Ok(TestUser {
            app: self,
            id,
            public_id,
            username: username.to_owned(),
            password,
        })
    }
}

impl TestUser<'_> {
    /// Local account ID for explicit test setup, e.g. Auth::provision_staff.
    pub fn id(&self) -> i64 {
        self.id
    }

    pub fn public_id(&self) -> crate::ObjectId {
        self.public_id
    }

    /// Return a fresh browser signed in through the regular session and
    /// CSRF endpoints. Never fabricate session cookies or skip a login check.
    pub async fn login(&self) -> Result<Client> {
        let mut client = self.app.client();
        let result = client
            .post_json(
                "/api/auth/login/",
                serde_json::json!({"username":self.username,"password":self.password}),
            )
            .await?;
        if result.status() != 200 || result.json()?["user"]["id"] != self.public_id.to_string() {
            return Err(Error::LoginRequired);
        }
        Ok(client)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json,
        response::{AppendHeaders, Redirect},
        routing::{get, post},
    };
    use serde_json::json;

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn a_stalled_body_obeys_the_selected_operation_timeout() -> Result<()> {
        use crate::prelude::*;
        use std::time::Duration;
        let root = tempfile::tempdir()?;
        let schema = || json!({"type":"object"});
        let route = Route::post("receive", "/receive/", schema, schema, |ctx| async move {
            ctx.json(json!({}))
        })
        .read_timeout(Duration::from_millis(20));
        let project =
            App::new("Intake")
                .middleware(Middleware::new(|_| async { Ok(()) }).on_response(
                    |request, _, headers| headers.set("X-App-Trace", request.request_id()),
                ))
                .accounts(Accounts::username())
                .route(route)
                .project(root.path())?;
        project.migrations().make()?;
        project.migration_command("apply").await?;
        let app = project.start().await?;
        let auth = app.auth()?;
        let password = UuidKey::<()>::new_v4()?.to_string();
        auth.create_user("slow", &password).await?;
        let anonymous = auth.session(None).await?;
        let session = auth.login(&anonymous, "slow", &password).await?;
        let stream = futures_util::stream::pending::<std::io::Result<Bytes>>();
        let request = Request::post("/receive/")
            .header(header::HOST, "127.0.0.1:8000")
            .header(header::ORIGIN, "http://127.0.0.1:8000")
            .header(
                header::COOKIE,
                format!("{}={}", crate::auth::cookie_name(false), session.token()),
            )
            .header("x-csrf-token", session.csrf())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from_stream(stream))
            .unwrap();
        let response =
            tokio::time::timeout(Duration::from_secs(5), app.client().router.oneshot(request))
                .await
                .expect("operation fell back to the application's 30 second deadline")
                .unwrap();
        assert_eq!(response.status().as_u16(), 408);
        assert_eq!(
            response.headers()["x-app-trace"],
            response.headers()["x-request-id"]
        );
        app.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn browser_state_follows_cookies_but_raw_headers_are_explicit() -> Result<()> {
        let router = Router::new()
            .route(
                "/api/session/",
                get(|headers: HeaderMap| async move {
                    let authenticated = headers
                        .get(header::COOKIE)
                        .is_some_and(|v| v.to_str().unwrap().contains("nuages=writer"));
                    Json(json!({"csrf": if authenticated {"new-token"} else {"old-token"}}))
                }),
            )
            .route(
                "/rotate",
                post(|| async {
                    let headers = [
                        (header::SET_COOKIE, "nuages=writer; HttpOnly; Path=/"),
                        (header::SET_COOKIE, "lang=en; Path=/"),
                    ];
                    (AppendHeaders(headers), Redirect::to("/next"))
                }),
            )
            .route(
                "/inspect",
                post(|h: HeaderMap| async move {
                    let read = |key: &str| h.get(key).and_then(|s| s.to_str().ok());
                    Json(json!({
                        "host": read("host"), "cookie": read("cookie"),
                        "origin": read("origin"), "csrf": read("x-csrf-token"),
                    }))
                }),
            );
        let mut a = Client::new(router.clone(), "http://localhost:8000");
        let mut b = Client::new(router, "http://localhost:8000");
        assert_eq!(a.csrf().await?, "old-token");
        let redirect = a.post_form("/rotate", &[]).await?.expect_status(303);
        assert_eq!(redirect.header("location"), Some("/next"));
        assert!(!format!("{redirect:?}").contains("writer"));
        let current = a.post_json("/inspect", json!({})).await?.json()?;
        assert_eq!(current["csrf"], "new-token");
        assert_eq!(current["origin"], "http://localhost:8000");
        assert_eq!(current["host"], "localhost:8000");
        assert!(current["cookie"].as_str().unwrap().contains("lang=en"));
        assert_eq!(b.csrf().await?, "old-token");
        let raw = a
            .raw(
                "POST",
                "/inspect",
                &[("Host", "another.test"), ("Cookie", "other=1")],
                &[],
            )
            .await?;
        assert_eq!(
            raw.json()?,
            json!({
                "host":"another.test", "cookie":"other=1", "origin":null, "csrf":null,
            })
        );
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite", feature = "files"))]
#[path = "client/attachments.rs"]
mod attachments;
