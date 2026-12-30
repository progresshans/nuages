//! One same-site browser origin uses credentials across ports. Other API
//! methods on the same URL remain unavailable to this frontend.
use super::{Reservation, login, owned, problem};
use nuages::{Client, TestResponse, prelude::*};
use serde_json::json;
use std::time::Duration;

const FRONT: &str = "http://127.0.0.1:5173";
const BOARD: &str = "https://board.example.test";
const HEADERS: &[&str] = &["Content-Type", "X-CSRF-Token"];
const PATH: &str = "/tickets/{id}/";
const FIRST: &str = "/tickets/1/";
const WINDOW: Duration = Duration::from_secs(120);

fn app() -> App {
    let count = Route::get(
        "count",
        PATH,
        || json!({"type":"integer"}),
        |ctx| async move {
            let mut cmd = ctx.snapshot().await?;
            let query = owned(&cmd)?;
            let total = cmd.count(&query).await?;
            cmd.rollback().await?;
            ctx.json(total)
        },
    )
    .version("v1")
    .rate_limit(1, WINDOW);
    let book = Route::post(
        "book",
        PATH,
        || json!({"type":"object"}),
        || json!({"type":"string"}),
        |ctx| async move {
            let mut cmd = ctx.command().await?;
            let owner = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
            let id = cmd
                .insert(vec![
                    Reservation::OWNER.set(Ref::new(owner)),
                    Reservation::TITLE.set(format!("Ticket {}", ctx.param("id")?)),
                ])
                .await?
                .id;
            cmd.commit().await?;
            ctx.json(id)
        },
    )
    .rate_limit(1, WINDOW);
    App::new("Ticket desk")
        .cors(FRONT, &["openapi", "session", "count"], &[])
        .cors(FRONT, &["login", "book"], HEADERS)
        .cors(BOARD, &["count"], &[])
        .accounts(Accounts::username().login_failure_limit(1, 120))
        .commands()
        .model::<Reservation>()
        .route(count)
        .route(book)
        .route(
            Route::delete("cancel", PATH, super::cancel)
                .query(QueryParam::integer("version").required()),
        )
}

fn permitted(response: &TestResponse, origin: &str) {
    assert_eq!(response.header("access-control-allow-origin"), Some(origin));
    assert_eq!(
        response.header("access-control-allow-credentials"),
        Some("true")
    );
    assert!(response.header("vary").unwrap().contains("Origin"));
    assert_eq!(response.header("cache-control"), Some("private, no-store"));
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
}

fn no_grant(response: &TestResponse) {
    for header in [
        "allow-origin",
        "allow-credentials",
        "allow-headers",
        "allow-methods",
        "expose-headers",
    ] {
        assert!(
            response
                .header(&format!("access-control-{header}"))
                .is_none()
        );
    }
}

async fn preflight(
    client: &mut Client,
    origin: &str,
    method: &str,
    fields: &str,
) -> Result<TestResponse> {
    let mut headers = vec![
        ("origin", origin),
        ("access-control-request-method", method),
    ];
    if !fields.is_empty() {
        headers.push(("access-control-request-headers", fields));
    }
    client.raw("OPTIONS", FIRST, &headers, &[]).await
}

async fn check_options(client: &mut Client) -> Result<()> {
    let response = preflight(client, FRONT, "POST", "X-CSRF-Token, content-type")
        .await?
        .expect_status(204);
    permitted(&response, FRONT);
    assert_eq!(
        response.header("access-control-allow-methods"),
        Some("POST")
    );
    assert_eq!(
        response.header("access-control-allow-headers"),
        Some("content-type, x-csrf-token")
    );
    assert!(
        response
            .header("vary")
            .unwrap()
            .contains("Access-Control-Request-Headers")
    );
    assert!(response.header("set-cookie").is_none() && response.bytes().is_empty());
    let subset = preflight(client, FRONT, "POST", "X-CSRF-Token")
        .await?
        .expect_status(204);
    assert_eq!(
        subset.header("access-control-allow-headers"),
        Some("x-csrf-token")
    );
    let head = preflight(client, BOARD, "HEAD", "")
        .await?
        .expect_status(204);
    permitted(&head, BOARD);
    assert_eq!(head.header("access-control-allow-methods"), Some("HEAD"));
    assert!(head.header("access-control-allow-headers").is_none());
    for (origin, method, fields) in [
        (FRONT, "POST", "Content-Type, X-Unlisted"),
        (FRONT, "DELETE", "X-CSRF-Token"),
        (FRONT, "PATCH", "Content-Type"),
        (BOARD, "POST", "X-CSRF-Token"),
        ("https://board.example.test.invalid", "GET", ""),
        ("null", "GET", ""),
    ] {
        let response = preflight(client, origin, method, fields)
            .await?
            .expect_status(403);
        no_grant(&response);
        assert!(response.header("set-cookie").is_none());
    }
    let duplicate = client
        .raw(
            "OPTIONS",
            FIRST,
            &[
                ("origin", FRONT),
                ("origin", BOARD),
                ("access-control-request-method", "POST"),
            ],
            &[],
        )
        .await?
        .expect_status(400);
    no_grant(&duplicate);
    Ok(())
}

async fn cross_login(client: &mut Client, password: &str) -> Result<String> {
    let session = client
        .raw("GET", "/api/session/", &[("origin", FRONT)], &[])
        .await?
        .expect_status(200);
    permitted(&session, FRONT);
    let csrf = session.json()?["csrf"].as_str().unwrap().to_owned();
    let body = serde_json::to_vec(&json!({"username":"guest","password":password}))?;
    let signed = client
        .raw(
            "POST",
            "/api/auth/login/",
            &[
                ("origin", FRONT),
                ("content-type", "application/json"),
                ("x-csrf-token", &csrf),
            ],
            &body,
        )
        .await?
        .expect_status(200);
    permitted(&signed, FRONT);
    let token = signed.json()?["csrf"].as_str().unwrap().to_owned();
    assert!(token != csrf);
    let stale = book(client, FRONT, &csrf).await?.expect_status(403);
    permitted(&stale, FRONT);
    Ok(token)
}

async fn book(client: &mut Client, origin: &str, token: &str) -> Result<TestResponse> {
    client
        .raw(
            "POST",
            FIRST,
            &[
                ("origin", origin),
                ("x-csrf-token", token),
                ("content-type", "application/json"),
            ],
            b"{}",
        )
        .await
}

#[tokio::test]
async fn preflight_and_rejections_do_not_spend_the_callers_business_quota() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = app().project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    for name in ["guest", "other"] {
        app.auth()?.create_user(name, &password).await?;
    }
    let mut client = app.client();
    check_options(&mut client).await?;
    let denied = client
        .raw("GET", "/api/session/", &[("origin", "null")], &[])
        .await?
        .expect_status(403);
    no_grant(&denied);
    assert!(denied.header("set-cookie").is_none());
    let spec = client
        .raw("GET", "/openapi.json", &[("origin", FRONT)], &[])
        .await?
        .expect_status(200);
    permitted(&spec, FRONT);
    let document = spec.json()?;
    let unauthorized = client
        .raw("GET", FIRST, &[("origin", FRONT)], &[])
        .await?
        .expect_status(401);
    permitted(&unauthorized, FRONT);
    assert_eq!(
        unauthorized.header("www-authenticate"),
        Some("Session realm=\"Nuages\"")
    );
    assert!(
        unauthorized
            .header("access-control-expose-headers")
            .unwrap()
            .split(',')
            .any(|h| h.trim().eq_ignore_ascii_case("www-authenticate"))
    );
    let operation = &document["paths"][PATH]["post"];
    assert_eq!(operation["x-rate-limit"]["requests"], 1);
    assert_eq!(
        operation["responses"]["429"]["$ref"],
        "#/components/responses/RateLimited"
    );
    assert!(
        document["paths"][PATH]["delete"]["responses"]
            .get("429")
            .is_none()
    );

    let token = cross_login(&mut client, &password).await?;
    let missing_origin = client
        .raw(
            "POST",
            FIRST,
            &[
                ("x-csrf-token", &token),
                ("content-type", "application/json"),
            ],
            b"{}",
        )
        .await?
        .expect_status(403);
    no_grant(&missing_origin);
    no_grant(&book(&mut client, BOARD, &token).await?.expect_status(403));
    no_grant(
        &client
            .raw(
                "DELETE",
                "/tickets/1/?version=1",
                &[("origin", FRONT), ("x-csrf-token", &token)],
                &[],
            )
            .await?
            .expect_status(403),
    );
    let untrusted = client
        .raw(
            "GET",
            FIRST,
            &[("origin", FRONT), ("host", "other.invalid")],
            &[],
        )
        .await?
        .expect_status(400);
    no_grant(&untrusted);
    let mut partner = login(&app, "guest", &password).await?;
    // Neither successful sign-in spent the credential budget. Exhausting it
    // does not consume the independent business quota of either session.
    let mut visitor = app.client();
    visitor
        .post_json(
            "/api/auth/login/",
            json!({"username":"guest","password":"wrong"}),
        )
        .await?
        .expect_status(422);
    visitor
        .post_json(
            "/api/auth/login/",
            json!({"username":"guest","password":password}),
        )
        .await?
        .expect_status(429);
    let (a, b) = tokio::join!(
        book(&mut client, FRONT, &token),
        partner.post_json("/tickets/2/", json!({}))
    );
    let mut statuses = [a?.status(), b?.status()];
    statuses.sort();
    assert_eq!(statuses, [200, 429]);
    let rejected = book(&mut client, FRONT, &token).await?;
    permitted(&rejected, FRONT);
    let seconds: u64 = rejected.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=WINDOW.as_secs()).contains(&seconds));
    problem(rejected, 429, "rate_limited")?;

    let count = client
        .raw("GET", FIRST, &[("origin", FRONT)], &[])
        .await?
        .expect_status(200);
    permitted(&count, FRONT);
    assert_eq!(count.json()?, 1);
    let limited = partner
        .raw("HEAD", FIRST, &[], &[])
        .await?
        .expect_status(429);
    let headers = &document["paths"][PATH]["get"]["responses"]["429"]["headers"];
    assert_eq!(headers["Retry-After"]["required"], true);
    assert!(limited.header("retry-after").is_some());
    assert_eq!(
        headers["API-Version"]["schema"]["const"].as_str(),
        limited.header("api-version")
    );

    let mut other = login(&app, "other", &password).await?;
    let saved = other.post_json(FIRST, json!({})).await?.expect_status(200);
    no_grant(&saved);
    let mut tx = app.snapshot().await?;
    assert_eq!(
        tx.count(&QuerySet::<Reservation>::new(Filter::all()))
            .await?,
        2
    );
    tx.rollback().await?;
    app.close().await;

    // Another app instance shares the database, but not these counters.
    let restarted = project.start().await?;
    login(&restarted, "other", &password)
        .await?
        .post_json(FIRST, json!({}))
        .await?
        .expect_status(200);
    restarted.close().await;
    Ok(())
}

#[test]
fn grants_and_throttles_fail_closed_during_assembly() -> Result<()> {
    let root = tempfile::tempdir()?;
    for origin in [
        "*",
        "null",
        "https://*.example.test",
        "http://public.example.test",
        "https://site.test/extra",
        "https://name@site.test",
    ] {
        assert!(
            app()
                .cors(origin, &["count"], &[])
                .project(root.path())
                .is_err()
        );
    }
    let read = || {
        Route::get(
            "extra",
            "/extra/",
            || json!({"type":"object"}),
            |ctx| async move { ctx.json(json!({})) },
        )
    };
    for invalid in [
        app().cors(FRONT, &["missing"], &[]),
        app().cors(FRONT, &["session"], &[]),
        app().cors(BOARD, &["login"], &["Content-Type"]),
        app().cors(BOARD, &["session"], &["*"]),
        app().cors(BOARD, &["session"], &["Cookie"]),
        app().route(read().public().rate_limit(1, WINDOW)),
        app().route(read().rate_limit(0, WINDOW)),
        app().route(read().rate_limit(1, Duration::ZERO)),
    ] {
        assert!(matches!(
            invalid.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}
