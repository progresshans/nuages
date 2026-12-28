//! The same hooks surround matched handlers, early rejections and fallbacks.
mod admission;
mod conditional;
mod headers;
mod lifecycle;
use nuages::{TestResponse, prelude::*};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

type Trace = Arc<Mutex<Vec<(&'static str, RequestInfo, Option<u16>)>>>;

fn layer(trace: &Trace, name: &'static str) -> Middleware {
    let entering = trace.clone();
    let leaving = trace.clone();
    Middleware::new(move |req| {
        let trace = entering.clone();
        async move {
            trace.lock().unwrap().push((name, req.clone(), None));
            tokio::task::yield_now().await;
            if name == "policy" {
                match req.route_name() {
                    Some("closed") => return Err(Error::Forbidden),
                    #[cfg(panic = "unwind")]
                    Some("guard_panic") => panic!("guard panic detail"),
                    _ => {}
                }
            }
            Ok(())
        }
    })
    .on_response(|req, status, headers| {
        headers.set("X-App-Trace", req.request_id())?;
        headers.set("X-App-Status", &status.to_string())
    })
    .after(move |req, status| {
        leaving
            .lock()
            .unwrap()
            .push((name, req.clone(), Some(status)));
        #[cfg(panic = "unwind")]
        if name == "policy" && req.route_name() == Some("observer_panic") {
            panic!("observer detail");
        }
    })
}

fn observed(
    trace: &Trace,
    response: TestResponse,
    status: u16,
    method: &str,
    route: Option<&str>,
    order: &[&str],
) -> Result<()> {
    let response = response.expect_status(status);
    let id = response.header("x-request-id").unwrap();
    assert_eq!(response.header("x-app-trace"), Some(id));
    assert_eq!(response.header("x-app-status").unwrap(), status.to_string());
    assert_eq!(response.header("cache-control"), Some("private, no-store"));
    if status >= 400 {
        assert_eq!(response.json()?["request_id"], id);
        assert!(!response.text()?.contains("panic detail"));
    }
    let calls = std::mem::take(&mut *trace.lock().unwrap());
    let mut actual = Vec::new();
    for (name, req, code) in calls {
        assert_eq!(req.request_id(), id);
        assert_eq!(req.route_name(), route);
        assert_eq!(req.method(), method);
        actual.push((name, code));
    }
    let expected: Vec<_> = order
        .iter()
        .map(|&name| (name, None))
        .chain(order.iter().rev().map(|&name| (name, Some(status))))
        .collect();
    assert_eq!(actual, expected);
    Ok(())
}

fn view(name: &str) -> Route {
    Route::get(
        name,
        &format!("/{name}/"),
        || json!({"type":"boolean"}),
        |ctx| async move { ctx.json(true) },
    )
    .public()
}

#[tokio::test]
async fn app_guards_run_in_order_and_observe_the_common_error_path() -> Result<()> {
    let trace = Trace::default();
    let all = &["outer", "policy", "inner"];
    let root = tempfile::tempdir()?;
    let app = App::new("Hooks")
        .route(view("open"))
        .middleware(layer(&trace, "outer"))
        .route(view("closed"))
        .middleware(layer(&trace, "policy"))
        .middleware(layer(&trace, "inner"))
        .route(
            Route::get(
                "failed",
                "/failed/",
                || json!({"type":"object"}),
                |ctx| async move {
                    if let Some(on) = ctx.query::<&str>("on")? {
                        on.parse::<Date>()
                            .map_err(|_| Error::field("on", "invalid_value"))?;
                    }
                    Err(Error::Conflict("full"))
                },
            )
            .query("on")
            .public(),
        );
    #[cfg(panic = "unwind")]
    let app = app
        .route(view("guard_panic"))
        .route(view("observer_panic"))
        .route(
            Route::get(
                "failed_panic",
                "/panic/",
                || json!({"type":"object"}),
                |_| async { panic!("handler panic detail") },
            )
            .public(),
        );
    let project = app.api_only().project(root.path())?;
    let api = project.describe();
    for status in ["409", "422"] {
        assert_eq!(
            api["paths"]["/failed/"]["get"]["responses"][status]["$ref"],
            "#/components/responses/Problem"
        );
    }
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    for (method, path, status, route) in [
        ("GET", "/open/", 200, Some("open")),
        ("HEAD", "/open/", 200, Some("open")),
        ("GET", "/openapi.json", 200, Some("openapi")),
        ("GET", "/failed/", 409, Some("failed")),
        ("GET", "/failed/?on=2027-02-29", 422, Some("failed")),
        ("GET", "/missing/", 404, None),
        ("PUT", "/open/", 405, None),
        ("OPTIONS", "/open/", 204, None),
        #[cfg(panic = "unwind")]
        ("GET", "/panic/", 500, Some("failed_panic")),
        #[cfg(panic = "unwind")]
        ("GET", "/observer_panic/", 200, Some("observer_panic")),
    ] {
        let response = client.raw(method, path, &[], &[]).await?;
        observed(&trace, response, status, method, route, all)?;
    }
    for (route, status) in [
        ("closed", 403),
        #[cfg(panic = "unwind")]
        ("guard_panic", 500),
    ] {
        let response = client.get(&format!("/{route}/")).await?;
        observed(&trace, response, status, "GET", Some(route), &all[..2])?;
    }
    let rejected = client
        .raw("GET", "/open/", &[("host", "untrusted.invalid")], &[])
        .await?
        .expect_status(400);
    assert!(rejected.header("x-app-trace").is_none());
    assert!(trace.lock().unwrap().is_empty());
    app.close().await;
    Ok(())
}

fn echo(name: &str) -> Route {
    let schema = || json!({"type":"object"});
    Route::post(
        name,
        &format!("/{name}/"),
        schema,
        schema,
        |mut ctx| async move {
            let body = ctx.input_document()?;
            ctx.json(body.as_value())
        },
    )
}

#[tokio::test]
async fn service_body_limits_can_only_tighten_the_application_ceiling() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = App::new("Input")
        .accounts(Accounts::username())
        .body_limit(128)
        .route(echo("small").body_limit(2))
        .route(echo("ordinary"))
        .route(echo("large").body_limit(512))
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("reader", &password).await?;
    let mut client = super::login(&app, "reader", &password).await?;
    client
        .post_json("/small/", json!({}))
        .await?
        .expect_status(200);
    client
        .post_json("/small/", json!({"a":1}))
        .await?
        .expect_status(413);
    for path in ["/ordinary/", "/large/"] {
        let reply = client
            .post_json(path, json!({"a":1}))
            .await?
            .expect_status(200);
        assert_eq!(reply.json()?, json!({"a":1}));
        client
            .post_json(path, json!({"a":"x".repeat(140)}))
            .await?
            .expect_status(413);
    }
    app.close().await;
    for invalid in [
        view("read").body_limit(10),
        echo("post").body_limit(0),
        echo("post").read_timeout(Duration::ZERO),
    ] {
        assert!(matches!(
            App::new("Limits")
                .accounts(Accounts::username())
                .route(invalid)
                .project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn download_metadata_and_streams_follow_normal_admission_and_completion() -> Result<()> {
    use futures_util::{StreamExt, stream};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let trace = Trace::default();
    let chunks = Arc::new(AtomicUsize::new(0));
    let sent = chunks.clone();
    let get = Route::download("export", "/report/{id}/", move |ctx| {
        let sent = sent.clone();
        async move {
            assert_eq!(ctx.route_name(), "export");
            assert_eq!(ctx.route_pattern(), "/report/{id}/");
            assert_eq!(ctx.language(), "en");
            let data =
                stream::iter([Ok(b"first".to_vec()), Ok(b"second".to_vec())]).inspect(move |_| {
                    sent.fetch_add(1, Ordering::Relaxed);
                });
            Response::stream_attachment("report.bin", data)?
                .with_header("X-App-Method", ctx.method())?
                .with_header("ETag", "\"example\"")
        }
    })
    .public();
    let dir = tempfile::tempdir()?;
    let project = App::new("Reports")
        .api_only()
        .middleware(layer(&trace, "reports"))
        .route(get)
        .route(
            Route::download("broken", "/broken/", |ctx| async move {
                ctx.json("wrong content")
            })
            .public(),
        )
        .route(
            Route::download("interrupted", "/interrupted/", |_| async move {
                Response::stream_attachment(
                    "report.bin",
                    stream::iter([Ok(b"prefix".to_vec()), Err(Error::Storage)]),
                )
            })
            .public(),
        )
        .project(dir.path())?;
    let responses = &project.describe()["paths"]["/report/{id}/"]["get"]["responses"];
    assert!(responses["200"]["content"]["application/octet-stream"].is_object());
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    for method in ["HEAD", "GET"] {
        let response = client
            .raw(method, "/report/713/?lang=en", &[], &[])
            .await?
            .expect_status(200);
        assert_eq!(response.header("x-app-method"), Some(method));
        assert_eq!(response.header("etag"), Some("\"example\""));
        assert_eq!(response.header("content-language"), Some("en"));
        assert_eq!(response.header("cache-control"), Some("private, no-store"));
        if method == "GET" {
            assert_eq!(response.bytes(), b"firstsecond");
            assert_eq!(chunks.load(Ordering::Relaxed), 2);
        } else {
            assert!(response.bytes().is_empty());
            assert_eq!(chunks.load(Ordering::Relaxed), 0);
        }
        let calls = std::mem::take(&mut *trace.lock().unwrap());
        assert_eq!(calls.len(), 2);
        for (_, info, status) in calls {
            assert_eq!(info.route_pattern(), Some("/report/{id}/"));
            assert_eq!(info.language(), status.map(|_| "en"));
        }
    }
    client.get("/broken/").await?.expect_status(500);
    assert!(matches!(
        client.get("/interrupted/").await,
        Err(Error::Internal)
    ));
    app.close().await;
    Ok(())
}

#[test]
fn application_headers_and_download_names_cannot_replace_framework_controls() -> Result<()> {
    for key in [
        "set-cookie",
        "Cache-Control",
        "access-control-allow-origin",
        "Content-Type",
        "x-request-id",
        "location",
        "content-security-policy",
        "connection",
        "X-App-",
    ] {
        assert!(Response::empty().with_header(key, "x").is_err());
    }
    assert!(
        Response::empty()
            .with_header("x-app-note", "bad\r\nvalue")
            .is_err()
    );
    assert!(Response::stream_attachment("../work.bin", futures_util::stream::empty()).is_err());
    Ok(())
}

#[cfg(feature = "csv")]
#[tokio::test]
async fn csv_routes_publish_their_format_and_preserve_multiline_input() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = App::new("Exports")
        .api_only()
        .route(
            Route::csv("sample", "/sample/", |_| async {
                Response::csv_attachment("sample.csv", ["name", "text"], [["연필", "a,\"b\"\nc"]])
            })
            .public(),
        )
        .project(root.path())?;
    assert!(
        project.describe()["paths"]["/sample/"]["get"]["responses"]["200"]["content"]["text/csv"]
            .is_object()
    );
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let file = app.client().get("/sample/").await?.expect_status(200);
    let mut reader = csv::Reader::from_reader(file.bytes());
    let record = reader.records().next().unwrap().unwrap();
    assert_eq!(&record[0], "연필");
    assert_eq!(&record[1], "a,\"b\"\nc");
    assert!(reader.records().next().is_none());
    app.close().await;
    Ok(())
}
