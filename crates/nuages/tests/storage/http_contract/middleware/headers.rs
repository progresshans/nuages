//! Request headers are selected per route. No raw transport handle escapes.
use nuages::prelude::*;
use serde_json::json;

fn version() -> Route {
    Route::get(
        "client",
        "/client/",
        || json!({"type":"boolean"}),
        |ctx| async move {
            for name in ["authorization", "cookie", "x-undeclared", "host", "origin"] {
                assert_eq!(ctx.header(name), None);
            }
            ctx.json(
                ctx.header("X-CLIENT-VERSION") == Some("marker")
                    && ctx.header("accept-language") == Some("en")
                    && ctx.header("if-none-match") == Some("tag")
                    && ctx.header("Prefer").is_none(),
            )
        },
    )
    .header(HeaderParam::text("X-Client-Version").max_len(6).required())
    .header("Accept-Language")
    .header("If-None-Match")
    .header("Prefer")
    .public()
}

#[test]
fn only_distinct_application_headers_can_be_declared() -> Result<()> {
    let root = tempfile::tempdir()?;
    for name in [
        "*",
        "x-client-version",
        "bad name",
        "Authorization",
        "cookie",
        "Origin",
        "HOST",
        "X-Csrf-Token",
        "X-CSRFToken",
        "Set-Cookie",
        "Proxy-Authorization",
        "X-Api-Key",
        "X-App-Secret",
        "Content-Type",
        "Content-Length",
        "X-Forwarded-For",
        "Transfer-Encoding",
        "Sec-WebSocket-Key",
        "X-Request-ID",
        "Access-Control-Request-Headers",
    ] {
        let app = App::new("Headers").route(version().header(name));
        assert!(
            matches!(app.project(root.path()), Err(Error::Schema(reason)) if reason.contains("header")),
            "{name}"
        );
    }
    App::new("Headers")
        .route(
            version()
                .header("Idempotency-Key")
                .header("X-Company-Region"),
        )
        .project(root.path())?;
    Ok(())
}

#[tokio::test]
async fn singleton_input_is_shared_with_the_matched_guard_but_redacted_from_debug() -> Result<()> {
    let root = tempfile::tempdir()?;
    let guard = Middleware::new(|request| async move {
        assert!(!format!("{request:?}").contains("marker"));
        assert_eq!(request.header("X-Undeclared"), None);
        assert_eq!(request.header("Cookie"), None);
        if request.route_name() == Some("client") {
            assert_eq!(request.header("x-client-version"), Some("marker"));
        } else {
            assert_eq!(request.header("x-client-version"), None);
        }
        Ok(())
    })
    .on_response(|request, _, response| {
        if request.header("X-Client-Version").is_some() {
            response.set("X-App-Version-Seen", "yes")?;
        }
        Ok(())
    });
    let project = App::new("Headers")
        .api_only()
        .middleware(guard)
        .route(version())
        .route(
            Route::get(
                "other",
                "/other/",
                || json!({"type":"boolean"}),
                |ctx| async move { ctx.json(ctx.header("X-Client-Version").is_none()) },
            )
            .public(),
        )
        .project(root.path())?;
    let spec = project.describe();
    let params = spec["paths"]["/client/"]["get"]["parameters"]
        .as_array()
        .unwrap();
    let header = params
        .iter()
        .find(|p| p["name"] == "X-Client-Version")
        .unwrap();
    assert_eq!(header["in"], "header");
    assert_eq!(header["required"], true);
    assert_eq!(header["schema"]["maxLength"], 6);
    assert!(
        params
            .iter()
            .any(|p| p["name"] == "Prefer" && p["required"] == false)
    );
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    let headers = [
        ("x-CLIENT-version", "marker"),
        ("if-none-match", "tag"),
        ("Accept-Language", "en"),
        ("X-Undeclared", "marker"),
        ("Cookie", "demo=marker"),
    ];
    let response = client
        .raw("GET", "/client/", &headers, &[])
        .await?
        .expect_status(200);
    assert_eq!(response.json()?, true);
    assert_eq!(response.header("x-app-version-seen"), Some("yes"));
    let other = client
        .raw("GET", "/other/", &headers, &[])
        .await?
        .expect_status(200);
    assert_eq!(other.json()?, true);
    assert_eq!(other.header("x-app-version-seen"), None);
    client
        .raw("GET", "/missing/", &headers, &[])
        .await?
        .expect_status(404);
    for invalid in [
        &[][..],
        &[("X-Client-Version", "a\tb")],
        &[("X-Client-Version", "marker-too-long")],
        &[
            ("X-Client-Version", "marker"),
            ("x-client-version", "again"),
        ],
        &[
            ("X-Client-Version", "marker"),
            ("Prefer", "one"),
            ("prefer", "two"),
        ],
    ] {
        let response = client
            .raw("GET", "/client/", invalid, &[])
            .await?
            .expect_status(400);
        assert!(!response.text()?.contains("marker"));
    }
    app.close().await;
    Ok(())
}
