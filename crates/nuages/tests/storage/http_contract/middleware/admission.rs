//! Hold handlers through the real router without relying on CPU speed or database locks.
use super::{Trace, echo, layer, view};
use nuages::{Client, prelude::*};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

const FRONT: &str = "http://127.0.0.1:5173";

async fn bounded<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("request admission made no progress")
}

#[derive(Default)]
struct Gate {
    entered: Notify,
    release: Notify,
}

impl Gate {
    async fn hold(&self, ctx: Context) -> Result<Response> {
        self.entered.notify_one();
        self.release.notified().await;
        ctx.json(true)
    }

    fn service(self: &Arc<Self>, trace: &Trace) -> App {
        let read = self.clone();
        let write = self.clone();
        App::new("Tickets")
            .accounts(Accounts::username())
            .api_only()
            .cors(FRONT, &["session"], &[])
            .middleware(layer(trace, "app"))
            .route(
                Route::get(
                    "report",
                    "/report/",
                    || json!({"type":"boolean"}),
                    move |ctx| {
                        let gate = read.clone();
                        async move { gate.hold(ctx).await }
                    },
                )
                .public(),
            )
            .route(Route::post(
                "book",
                "/book/",
                || json!({"type":"object"}),
                || json!({"type":"boolean"}),
                move |ctx| {
                    let gate = write.clone();
                    async move { gate.hold(ctx).await }
                },
            ))
            .route(view("public"))
            .route(echo("edit"))
    }
}

async fn rejected_session(client: &mut Client) -> Result<()> {
    let response = bounded(client.raw("GET", "/api/session/", &[("origin", FRONT)], &[]))
        .await?
        .expect_status(503);
    let id = response.header("x-request-id").expect("request id");
    let problem = response.json()?;
    assert!(!id.is_empty());
    assert_eq!(problem["request_id"], id);
    assert_eq!(problem["code"], "unavailable");
    assert_eq!(response.header("access-control-allow-origin"), Some(FRONT));
    assert_eq!(
        response.header("access-control-allow-credentials"),
        Some("true")
    );
    assert!(response.header("vary").unwrap().contains("Origin"));
    assert!(response.header("set-cookie").is_none());
    assert!(response.header("x-app-trace").is_none());
    Ok(())
}

#[tokio::test]
async fn clones_share_admission_before_hooks_and_session_storage() -> Result<()> {
    let gate = Arc::new(Gate::default());
    let trace = Trace::default();
    let app = gate.service(&trace).request_capacity(1, 0).test().await?;
    let separate = gate
        .service(&Trace::default())
        .request_capacity(1, 0)
        .test()
        .await?;
    let metrics = app.metrics();
    let mut client = app.client();
    let mut clone = client.clone();
    let report = tokio::spawn(async move { clone.get("/report/").await });
    bounded(gate.entered.notified()).await;
    let before = metrics.database_snapshot().attempts;
    rejected_session(&mut client).await?;
    assert_eq!(metrics.database_snapshot().attempts, before);
    assert_eq!(trace.lock().unwrap().len(), 1);
    let live = metrics.request_snapshot();
    assert_eq!((live.active, live.waiting, live.rejected), (1, 0, 1));
    // The fallback and automatic OPTIONS route use the same gate.
    for (method, path) in [("GET", "/missing/"), ("OPTIONS", "/report/")] {
        let blocked = bounded(client.raw(method, path, &[], &[]))
            .await?
            .expect_status(503);
        assert_eq!(blocked.json()?["code"], "unavailable");
        assert!(blocked.header("x-request-id").is_some());
    }
    assert_eq!(metrics.request_snapshot().rejected, 3);
    assert_eq!(trace.lock().unwrap().len(), 1);
    bounded(separate.client().get("/public/"))
        .await?
        .expect_status(200);
    assert_eq!(separate.metrics().request_snapshot().rejected, 0);
    // Dropping a running handler returns its seat; only a dropped
    // admission waiter increments the queue cancellation counter.
    report.abort();
    assert!(bounded(report).await.unwrap_err().is_cancelled());
    assert_eq!(metrics.request_snapshot().cancelled, 0);
    client.get("/api/session/").await?.expect_status(200);
    assert!(metrics.database_snapshot().attempts > before);
    assert_eq!(metrics.request_snapshot().active, 0);
    separate.close().await?;
    app.close().await
}

#[tokio::test]
async fn reserved_reads_pass_waiting_writes_and_cancelled_places_are_reused() -> Result<()> {
    let gate = Arc::new(Gate::default());
    let trace = Trace::default();
    let app = gate
        .service(&trace)
        .request_capacity(2, 1)
        .request_read_reserve(1)
        .test()
        .await?;
    let mut client = app.user("reader").await?;
    client.csrf().await?;
    let metrics = app.metrics();
    trace.lock().unwrap().clear();

    let mut writer = client.clone();
    let book = tokio::spawn(async move { writer.post_json("/book/", json!({})).await });
    bounded(gate.entered.notified()).await;
    let enqueue = || {
        let mut waiting = client.clone();
        tokio::spawn(async move { waiting.post_json("/edit/", json!({})).await })
    };
    let queued = async || {
        while metrics.request_snapshot().waiting != 1 {
            tokio::task::yield_now().await;
        }
    };
    let before = metrics.database_snapshot().attempts;
    let abandoned = enqueue();
    bounded(queued()).await;
    let mut excess = client.clone();
    bounded(excess.post_json("/edit/", json!({})))
        .await?
        .expect_status(503);
    assert_eq!(metrics.database_snapshot().attempts, before);
    assert_eq!(trace.lock().unwrap().len(), 1);

    let mut visitor = app.client();
    bounded(visitor.get("/public/")).await?.expect_status(200);
    let head = bounded(visitor.raw("HEAD", "/public/", &[], &[])).await?;
    assert!(head.expect_status(200).bytes().is_empty());
    let live = metrics.request_snapshot();
    assert_eq!((live.active, live.waiting, live.rejected), (1, 1, 1));

    abandoned.abort();
    assert!(bounded(abandoned).await.unwrap_err().is_cancelled());
    let released = metrics.request_snapshot();
    assert_eq!(
        (released.active, released.waiting, released.cancelled),
        (1, 0, 1)
    );
    let accepted = enqueue();
    bounded(queued()).await;
    gate.release.notify_one();
    bounded(book).await.unwrap()?.expect_status(200);
    bounded(accepted).await.unwrap()?.expect_status(200);
    let done = metrics.request_snapshot();
    assert_eq!((done.active, done.waiting, done.timed_out), (0, 0, 0));
    app.close().await
}

#[tokio::test]
async fn queue_expiry_does_not_interrupt_the_active_request() -> Result<()> {
    let gate = Arc::new(Gate::default());
    let trace = Trace::default();
    let app = gate
        .service(&trace)
        .request_capacity(1, 1)
        .request_wait_timeout(Duration::from_millis(50))
        .test()
        .await?;
    let metrics = app.metrics();
    let mut reader = app.client();
    let report = tokio::spawn(async move { reader.get("/report/").await });
    bounded(gate.entered.notified()).await;
    let before = metrics.database_snapshot().attempts;
    rejected_session(&mut app.client()).await?;
    assert_eq!(trace.lock().unwrap().len(), 1);
    assert_eq!(metrics.database_snapshot().attempts, before);
    let live = metrics.request_snapshot();
    assert_eq!((live.active, live.waiting), (1, 0));
    assert_eq!((live.rejected, live.timed_out, live.cancelled), (0, 1, 0));
    gate.release.notify_one();
    bounded(report).await.unwrap()?.expect_status(200);
    bounded(app.client().get("/public/"))
        .await?
        .expect_status(200);
    assert_eq!(metrics.request_snapshot().active, 0);
    app.close().await
}

#[test]
fn invalid_capacity_and_reserves_are_rejected_offline() -> Result<()> {
    let root = tempfile::tempdir()?;
    for invalid in [
        App::new("Invalid").request_wait_timeout(Duration::ZERO),
        App::new("Invalid").request_wait_timeout(Duration::MAX),
        App::new("Invalid").request_capacity(u32::MAX, 1),
        App::new("Desk").request_capacity(0, 1),
        App::new("Desk")
            .request_capacity(2, 1)
            .request_read_reserve(2),
        App::new("Desk").request_read_reserve(1),
    ] {
        assert!(invalid.project(root.path()).is_err());
    }
    App::new("Desk")
        .request_capacity(2, 0)
        .request_read_reserve(1)
        .project(root.path())?;
    Ok(())
}

#[tokio::test]
async fn response_and_cancel_hooks_run_before_the_seat_is_released() -> Result<()> {
    use std::sync::{Mutex, OnceLock};
    let metrics = Arc::new(OnceLock::<nuages::Metrics>::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = {
        let metrics = metrics.clone();
        let seen = seen.clone();
        move |phase: &'static str| {
            let active = metrics.get().unwrap().request_snapshot().active;
            seen.lock().unwrap().push((phase, active));
        }
    };
    let headers = record.clone();
    let after = record.clone();
    let hooks = Middleware::new(|_| async { Ok(()) })
        .on_response(move |_, _, _| {
            headers("headers");
            Ok(())
        })
        .after(move |_, _| after("after"))
        .on_cancel(move |_| record("cancel"));
    let gate = Arc::new(Gate::default());
    let app = gate
        .service(&Trace::default())
        .middleware(hooks)
        .request_capacity(1, 0)
        .test()
        .await?;
    assert!(metrics.set(app.metrics()).is_ok());
    let mut client = app.client();
    for (path, status) in [("/public/", 200), ("/missing/", 404)] {
        client.get(path).await?.expect_status(status);
        assert_eq!(
            std::mem::take(&mut *seen.lock().unwrap()),
            [("headers", 1), ("after", 1)]
        );
        assert_eq!(app.metrics().request_snapshot().active, 0);
    }

    let report = tokio::spawn(async move { client.get("/report/").await });
    bounded(gate.entered.notified()).await;
    report.abort();
    assert!(bounded(report).await.unwrap_err().is_cancelled());
    assert_eq!(*seen.lock().unwrap(), [("cancel", 1)]);
    assert_eq!(app.metrics().request_snapshot().active, 0);
    app.close().await
}
