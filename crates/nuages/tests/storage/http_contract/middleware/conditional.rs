use nuages::prelude::*;
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const CLIENT: &str = "https://watch.example";
const URL: &str = "/watch/?lang=en";
const MATCH: &str = "If-None-Match";

#[test]
fn a_conditional_route_owns_the_json_get_precondition() -> Result<()> {
    let root = tempfile::tempdir()?;
    for route in [
        Route::get(
            "duplicate",
            "/get/",
            || json!({}),
            |_| async { Response::json(200, false) },
        )
        .conditional()
        .header("if-none-match"),
        Route::post(
            "write",
            "/post/",
            || json!({"type":"object"}),
            || json!({}),
            |_| async { Response::json(200, true) },
        )
        .conditional(),
        Route::download("file", "/file/", |_| async { Ok(Response::empty()) }).conditional(),
    ] {
        let definition = App::new("Invalid")
            .accounts(Accounts::username())
            .route(route);
        assert!(
            matches!(definition.project(root.path()), Err(Error::Schema(reason)) if reason.contains("conditional"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn conditional_reads_validate_authorized_content_and_keep_wire_headers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    let project = App::new("Watch")
        .accounts(Accounts::username())
        .middleware(
            Middleware::new(|_| async { Ok(()) })
                .on_response(|_, status, headers| headers.set("X-App-Status", &status.to_string())),
        )
        .route(
            Route::get(
                "watch",
                "/watch/",
                || json!({"type":"string"}),
                move |ctx| {
                    count.fetch_add(1, Ordering::Relaxed);
                    async move { ctx.json(ctx.language()) }
                },
            )
            .conditional()
            .version("v2"),
        )
        .route(
            Route::get(
                "broken",
                "/broken/",
                || json!({"type":"string"}),
                |ctx| async move { ctx.json(17) },
            )
            .conditional(),
        )
        .route(
            Route::get(
                "conflict",
                "/conflict/",
                || json!({"type":"boolean"}),
                |ctx| async move { ctx.json(true)?.with_header("ETag", "\"manual\"") },
            )
            .conditional(),
        )
        .cors(CLIENT, &["watch"], &[MATCH])
        .cors("https://other.example", &["watch"], &[])
        .project(root.path())?;
    let op = &project.describe()["paths"]["/watch/"]["get"];
    assert!(
        op["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["in"] == "header" && p["name"] == MATCH && p["required"] == false)
    );
    for status in ["200", "304"] {
        assert_eq!(op["responses"][status]["headers"]["ETag"]["required"], true);
    }
    assert!(op["responses"]["304"].get("content").is_none());
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    app.client()
        .raw("GET", URL, &[(MATCH, "*")], &[])
        .await?
        .expect_status(401);
    assert_eq!(hits.load(Ordering::Relaxed), 0);
    let mut client = app.test_user("watcher").await?.login().await?;
    let first = client.get(URL).await?.expect_status(200);
    assert_eq!(first.json()?, "en");
    let tag = first.header("etag").unwrap();
    let strong = tag.strip_prefix("W/").unwrap();
    let length = first.bytes().len().to_string();
    for (method, value) in [
        ("GET", tag),
        ("HEAD", strong),
        ("GET", "*"),
        (
            "GET",
            &format!("\"tag,with,commas\",  {strong} , W/\"another\""),
        ),
    ] {
        let response = client
            .raw(method, URL, &[("origin", CLIENT), (MATCH, value)], &[])
            .await?
            .expect_status(304);
        assert!(response.bytes().is_empty());
        assert_eq!(response.header("content-length"), Some(length.as_str()));
        assert_eq!(response.header("content-type"), None);
        assert_eq!(response.header("etag"), Some(tag));
        assert_eq!(response.header("cache-control"), Some("private, no-store"));
        assert_eq!(response.header("api-version"), Some("v2"));
        assert_eq!(response.header("x-app-status"), Some("304"));
        assert_eq!(response.header("access-control-allow-origin"), Some(CLIENT));
        assert!(
            response
                .header("access-control-expose-headers")
                .unwrap()
                .contains("ETag")
        );
    }
    assert_eq!(hits.load(Ordering::Relaxed), 5);
    let other = client
        .raw("GET", URL, &[("origin", "https://other.example")], &[])
        .await?
        .expect_status(200);
    assert!(
        !other
            .header("access-control-expose-headers")
            .unwrap()
            .contains("ETag")
    );
    client
        .raw("GET", URL, &[(MATCH, "\"older\""), (MATCH, tag)], &[])
        .await?
        .expect_status(304);
    for value in ["\"other\"", "*, \"bad\"", &format!("{tag}, broken")] {
        client
            .raw("GET", URL, &[(MATCH, value)], &[])
            .await?
            .expect_status(200);
    }
    let changed = client
        .raw("GET", "/watch/?lang=ko", &[(MATCH, tag)], &[])
        .await?
        .expect_status(200);
    assert_eq!(changed.json()?, "ko");
    assert_ne!(changed.header("etag"), Some(tag));
    for path in ["/broken/", "/conflict/"] {
        let error = client
            .raw("GET", path, &[(MATCH, "*")], &[])
            .await?
            .expect_status(500);
        assert_eq!(error.header("etag"), None);
    }
    app.close().await;
    Ok(())
}
