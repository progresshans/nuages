//! Exercise actual router futures, including a dropped request that never
//! produces an HTTP response. No per-request state may bleed into the next one.
use nuages::prelude::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

// Neither Clone nor Debug is required for request values.
struct Marker(String);

fn provider() -> Middleware {
    Middleware::provide(|request| async move {
        assert!(request.request_data::<Marker>().is_none());
        Ok(Marker(format!("private-{}", request.request_id())))
    })
}

#[tokio::test]
async fn typed_snapshots_and_headers_follow_each_request_without_exposing_metadata() -> Result<()> {
    let root = tempfile::tempdir()?;
    assert!(matches!(
        App::new("Duplicate")
            .route(super::view("known"))
            .middleware(provider())
            .middleware(provider())
            .api_only()
            .project(root.path()),
        Err(Error::Schema(_))
    ));
    let outer = provider().on_response(|request, _, headers| {
        let id = request.request_data::<String>().ok_or(Error::Internal)?;
        headers.set("X-App-First", id)?;
        headers.set("X-App-Layer", "outer")?;
        headers.set("X-App-Owner", "outer")
    });
    let inner = Middleware::provide(|request| async move {
        let id = request.request_id();
        let value = request.request_data::<Marker>().ok_or(Error::Internal)?;
        assert_eq!(value.0, format!("private-{id}"));
        assert!(!format!("{request:?}").contains("private-"));
        Ok(id.to_owned())
    })
    .on_response(|_, _, headers| {
        headers.set("x-app-layer", "inner")?;
        headers.set("x-app-owner", "inner")
    });
    // Never publish a partial set of headers or change the response if
    // a layer fails after the handler completed.
    let invalid = Middleware::new(|_| async { Ok(()) }).on_response(|_, _, headers| {
        headers.set("X-App-Partial", "discard")?;
        headers.set("X-Request-Id", "overwrite")
    });
    let app = App::new("Scope")
        .accounts(Accounts::username().signup())
        .api_only()
        .middleware(outer)
        .middleware(inner)
        .middleware(invalid);
    #[cfg(panic = "unwind")]
    let app = app.middleware(
        Middleware::new(|_| async { Ok(()) }).on_response(|_, _, headers| {
            headers.set("X-App-Partial", "panic")?;
            panic!("never send this detail")
        }),
    );
    let project = app
        .route(
            Route::get(
                "probe",
                "/probe/",
                || json!({"type":"string"}),
                |ctx| async move {
                    tokio::task::yield_now().await;
                    let local = ctx.request_data::<Marker>().ok_or(Error::Internal)?;
                    let id = ctx.request_data::<String>().ok_or(Error::Internal)?;
                    assert_eq!(local.0, format!("private-{id}"));
                    assert_eq!(ctx.request_id(), id);
                    ctx.json(id)?.with_header("X-App-Owner", "handler")
                },
            )
            .public(),
        )
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut a = app.client();
    let mut b = app.client();
    let (first, second) = tokio::join!(a.get("/probe/"), b.get("/probe/"));
    let pair = [first?, second?];
    assert_ne!(
        pair[0].header("x-request-id"),
        pair[1].header("x-request-id")
    );
    for response in pair {
        let response = response.expect_status(200);
        let id = response.header("x-request-id").unwrap();
        assert_eq!(response.json()?, id);
        assert_eq!(response.header("x-app-first"), Some(id));
        assert_eq!(response.header("x-app-layer"), Some("inner"));
        assert_eq!(response.header("x-app-owner"), Some("handler"));
        assert!(response.header("x-app-partial").is_none());
    }
    // A failing response hook must not turn a committed mutation into an error.
    let password = UuidKey::<()>::new_v4()?.to_string();
    let created = a
        .post_json(
            "/api/auth/signup/",
            json!({"username":"writer","password":password}),
        )
        .await?
        .expect_status(201);
    assert!(created.header("x-app-partial").is_none());
    assert_eq!(
        created.header("x-app-first"),
        created.header("x-request-id")
    );
    assert_eq!(
        app.auth()?
            .find_user("writer")
            .await?
            .public_id()
            .to_string(),
        created.json()?["id"].as_str().unwrap()
    );
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn dropped_guard_and_handler_run_only_entered_cancellation_hooks_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let reached = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut app = App::new("Interruption").api_only();
    for name in ["outer", "policy", "inner"] {
        let signal = reached.clone();
        let completed = calls.clone();
        let cancelled = calls.clone();
        app = app.middleware(
            Middleware::new(move |request| {
                let signal = signal.clone();
                async move {
                    if name == "policy" && request.route_name() == Some("guard") {
                        signal.notify_one();
                        std::future::pending::<()>().await;
                    }
                    Ok(())
                }
            })
            .after(move |req, _| {
                completed
                    .lock()
                    .unwrap()
                    .push(("after", name, req.request_id().to_owned()))
            })
            .on_cancel(move |req| {
                cancelled
                    .lock()
                    .unwrap()
                    .push(("cancel", name, req.request_id().to_owned()));
                #[cfg(panic = "unwind")]
                if name == "policy" {
                    panic!("outer cleanup must still run");
                }
            }),
        );
    }
    let signal = reached.clone();
    let project = app
        .route(super::view("guard"))
        .route(
            Route::get(
                "handler",
                "/handler/",
                || json!({"type":"boolean"}),
                move |_| {
                    let signal = signal.clone();
                    async move {
                        signal.notify_one();
                        std::future::pending::<Result<Response>>().await
                    }
                },
            )
            .public(),
        )
        .project(root.path())?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    for (path, order) in [
        ("/guard/", vec!["policy", "outer"]),
        ("/handler/", vec!["inner", "policy", "outer"]),
    ] {
        {
            let work = client.get(path);
            tokio::pin!(work);
            tokio::select! {
                _ = reached.notified() => {},
                _ = &mut work => panic!("a stalled request should not complete"),
            }
        }
        let trace = std::mem::take(&mut *calls.lock().unwrap());
        assert_eq!(trace.iter().map(|e| e.1).collect::<Vec<_>>(), order);
        assert!(
            trace
                .iter()
                .all(|entry| entry.0 == "cancel" && entry.2 == trace[0].2)
        );
    }
    assert_eq!(app.metrics().snapshot().interrupted, 2);
    app.close().await;
    Ok(())
}
