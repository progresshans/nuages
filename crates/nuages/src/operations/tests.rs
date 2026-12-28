use crate::{
    App, Context, Error, Result, Route,
    db::{self, Pool},
    tasks::{Outcome, Retry, State, Task, TaskKey},
};
use serde_json::json;
use std::{
    io::{Read, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::Notify, time::timeout};

const WATCHDOG: Duration = Duration::from_secs(5);

fn request(
    addr: std::net::SocketAddr,
    path: &'static str,
) -> tokio::task::JoinHandle<std::io::Result<String>> {
    tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let mut stream = std::net::TcpStream::connect_timeout(&addr, WATCHDOG)?;
        stream.set_read_timeout(Some(WATCHDOG))?;
        stream.set_write_timeout(Some(WATCHDOG))?;
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        )?;
        let mut body = String::new();
        stream.read_to_string(&mut body)?;
        Ok(body)
    })
}

#[tokio::test]
async fn http_only_leaves_committed_work_and_schedule_for_the_next_server() -> Result<()> {
    use crate::{
        prelude::{Accounts, Key, Model, User},
        tasks::{Missed, Schedule},
    };

    #[derive(Model)]
    #[model(name = "dispatch.Note", table = "dispatch_note")]
    struct Note {
        id: Key<Self>,
        title: String,
    }

    const KEY: TaskKey = TaskKey::new("dispatch.refresh", 1);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let retry = Retry::new(2, Duration::from_secs(1), Duration::from_secs(3));
    let root = tempfile::tempdir()?;
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let addr = socket.local_addr()?;
    let project = App::new("Dispatch")
        .api_only()
        .listener_origin(addr)
        .health_checks("/ops/", Duration::from_secs(1))
        .accounts(Accounts::username())
        .commands()
        .model::<Note>()
        .task(Task::idempotent(KEY, retry, move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Outcome::Done)
        }))
        .schedule(
            Schedule::daily("daily", KEY, "UTC", "00:00".parse()?, Missed::Latest)
                .starting("2000-01-01".parse()?),
        )
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?.without_workers();
    let sender = app.test_user("operator").await?;
    let mut command = app.command(Key::<User>::new(sender.id())?).await?;
    let note = command
        .insert(vec![Note::TITLE.set("ready".into())])
        .await?;
    command
        .record(note.id, "saved", &["title"], 1, true)
        .await?;
    command.commit().await?;
    let task = app.tasks().enqueue(KEY, "manual").await?;
    assert_eq!(app.tasks().backlog().await?.due, 1);
    let metrics = app.metrics();
    let pool = app.state.pool.clone();
    let probe = request(addr, "/ops/ready/");
    timeout(
        WATCHDOG,
        app.serve_with_shutdown(socket, async {
            let response = probe.await.unwrap().unwrap();
            assert!(response.starts_with("HTTP/1.1 204"), "{response}");
            // Both automatic loops normally tick immediately on startup.
            tokio::time::sleep(Duration::from_millis(20)).await;
        }),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    assert!(metrics.snapshot().draining);
    assert!(pool.acquire().await.is_err());

    let app = project.start().await?;
    let tasks = app.tasks();
    let jobs = app.jobs().unwrap();
    assert!(jobs.notifications().await?.is_empty());
    assert_eq!(tasks.get(&task).await?.state, State::Queued);
    assert_eq!(tasks.list().await?.len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let scheduled = db::query_scalar::<i64>("SELECT COUNT(*) FROM nuages_task_schedule")
        .fetch_one(&app.state.pool)
        .await?;
    assert_eq!(scheduled, 0);

    // The normal server processes the manual job, the first due schedule
    // and exactly one local notification without any explicit drain call.
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    timeout(
        WATCHDOG,
        app.serve_with_shutdown(socket, async {
            loop {
                let records = tasks.list().await.unwrap();
                if records.len() >= 2
                    && records.iter().all(|r| r.state == State::Done)
                    && !jobs.notifications().await.unwrap().is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }),
    )
    .await
    .map_err(|_| Error::Timeout)??;
    let checked = project.start().await?;
    let jobs = checked.jobs().unwrap();
    let delivered = jobs.notifications().await?;
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].object_id, note.id.to_string());
    assert!(!jobs.deliver_one().await?);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(checked.tasks().get(&task).await?.state, State::Done);
    checked.close().await;
    Ok(())
}

#[tokio::test]
async fn closed_pool_is_a_failed_checkout_not_a_cancellation() -> Result<()> {
    let pool = Pool::from(sqlx::SqlitePool::connect("sqlite::memory:").await?);
    let metrics = pool.metrics().clone();
    pool.close().await;
    assert!(pool.acquire().await.is_err());
    let db = metrics.database_snapshot();
    assert_eq!(
        (db.attempts, db.pending, db.failures, db.cancelled),
        (1, 0, 1, 0)
    );
    Ok(())
}

#[tokio::test]
async fn an_interrupted_external_attempt_requires_reconciliation_after_restart() -> Result<()> {
    const KEY: TaskKey = TaskKey::new("agenda.send", 1);
    let started = Arc::new(Notify::new());
    let signal = started.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let retry = Retry::new(3, Duration::from_secs(1), Duration::from_secs(3));
    let dir = tempfile::tempdir()?;
    let project = App::new("Worker")
        .api_only()
        .task(Task::external(KEY, retry, move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            signal.notify_one();
            std::future::pending::<Outcome>()
        }))
        .shutdown_timeout(Duration::from_millis(25))
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let tasks = app.tasks();
    let id = tasks.enqueue(KEY, "invoice-35").await?;
    let result = timeout(WATCHDOG, app.worker_with_shutdown(started.notified()))
        .await
        .map_err(|_| Error::Timeout)?;
    assert!(matches!(result, Err(Error::ShutdownTimeout)));
    assert!(matches!(
        tasks.enqueue(KEY, "late").await,
        Err(Error::Unavailable)
    ));

    let app = project.start().await?;
    let tasks = app.tasks();
    assert_eq!(tasks.get(&id).await?.state, State::Running);
    let pending = tasks.backlog().await?;
    assert_eq!(
        (pending.running, pending.expired, pending.unknown),
        (1, 0, 0)
    );
    // Advance the stored lease only. No waiting on the default five-minute timer.
    db::query("UPDATE nuages_task SET ready_at=0 WHERE id=?")
        .bind(&id)
        .execute(&app.state.pool)
        .await?;
    let expired = tasks.backlog().await?;
    assert_eq!(
        (expired.running, expired.expired, expired.unknown),
        (1, 1, 0)
    );
    assert!(tasks.run_one().await?);
    assert_eq!(tasks.get(&id).await?.state, State::Unknown);
    let uncertain = tasks.backlog().await?;
    assert_eq!(
        (uncertain.running, uncertain.expired, uncertain.unknown),
        (0, 0, 1)
    );
    assert!(!tasks.run_one().await?);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn forced_shutdown_distinguishes_a_queued_post_from_admitted_work() -> Result<()> {
    // Trigger the same watch as the end of the shutdown grace period,
    // only once one request has entered a hook and the next is waiting.
    let app = App::new("Shutdown")
        .accounts(crate::auth::Accounts::username())
        .request_capacity(1, 1)
        .shutdown_timeout(WATCHDOG)
        .middleware(crate::Middleware::new(|_| std::future::pending()))
        .test()
        .await?;
    let mut first = app.client();
    let mut second = app.client();
    let metrics = app.metrics();
    let stop = async {
        while metrics.request_snapshot().waiting != 1 {
            tokio::task::yield_now().await;
        }
        app.state.abort_http.as_ref().unwrap().send_replace(true);
    };
    let (active, waiting, ()) = timeout(WATCHDOG, async {
        tokio::join!(biased;
            first.raw("POST", "/api/auth/login/", &[], &[]),
            second.raw("POST", "/api/auth/login/", &[], &[]),
            stop,
        )
    })
    .await
    .map_err(|_| Error::Timeout)?;
    assert_eq!(active?.expect_status(500).json()?["code"], "commit_unknown");
    assert_eq!(waiting?.expect_status(503).json()?["code"], "unavailable");
    let final_counts = metrics.request_snapshot();
    assert_eq!(
        (
            final_counts.active,
            final_counts.waiting,
            final_counts.cancelled
        ),
        (0, 0, 1)
    );
    app.close().await
}

#[tokio::test]
async fn real_http_shutdown_drains_or_cancels_pending_handlers_and_closes_the_pool() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(
        App::new("HTTP")
            .shutdown_timeout(Duration::ZERO)
            .project(dir.path())
            .is_err()
    );
    for expire in [false, true] {
        let root = tempfile::tempdir()?;
        let socket = TcpListener::bind("127.0.0.1:0").await?;
        let addr = socket.local_addr()?;
        let started = Arc::new(Notify::new());
        let finish = Arc::new(Notify::new());
        let signal = started.clone();
        let gate = finish.clone();
        let route = Route::get(
            "slow",
            "/slow/",
            || json!({"type":"integer"}),
            move |ctx: Context| {
                let signal = signal.clone();
                let gate = gate.clone();
                async move {
                    let _lease = ctx.state.pool.acquire().await?;
                    signal.notify_one();
                    gate.notified().await;
                    ctx.json(42)
                }
            },
        )
        .public();
        let mut app = App::new("HTTP")
            .middleware(crate::Middleware::new(|_| async { Ok(()) }).on_response(
                |_, status, headers| headers.set("X-App-Outcome", &status.to_string()),
            ))
            .connections(1)
            .api_only()
            .listener_origin(addr)
            .health_checks("/ops/", Duration::from_secs(1))
            .route(route);
        if expire {
            app = app.shutdown_timeout(Duration::from_millis(25));
        }
        let project = app.project(root.path())?;
        project.migrations().make()?;
        project.migration_command("apply").await?;
        let app = project.start().await?;
        let metrics = app.metrics();
        let pool = app.state.pool.clone();
        let mut probe = app.client();
        let call = request(addr, "/slow/");
        let observe = async {
            while !metrics.snapshot().draining {
                tokio::task::yield_now().await;
            }
            probe.get("/ops/ready/").await?.expect_status(503);
            let stopped = probe.get("/slow/").await?.expect_status(503);
            assert!(stopped.header("x-app-outcome").is_none());
            if !expire {
                finish.notify_one();
            }
            Ok::<_, Error>(())
        };
        let (result, observed, response) = timeout(WATCHDOG, async {
            tokio::join!(
                app.serve_with_shutdown(socket, started.notified()),
                observe,
                call
            )
        })
        .await
        .map_err(|_| Error::Timeout)?;
        observed?;
        let response = response.map_err(|_| Error::Internal)??;
        let expected = if expire { "408" } else { "200" };
        assert!(
            response
                .to_ascii_lowercase()
                .contains(&format!("x-app-outcome: {expected}"))
        );
        if expire {
            assert!(matches!(result, Err(Error::ShutdownTimeout)));
            assert!(response.starts_with("HTTP/1.1 408"));
            assert_eq!(metrics.snapshot().interrupted, 1);
        } else {
            result?;
            assert!(response.starts_with("HTTP/1.1 200"));
            assert_eq!(metrics.snapshot().interrupted, 0);
        }
        assert!(pool.acquire().await.is_err());
        assert_eq!(metrics.snapshot().in_flight, 0);
        project.start().await?.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn a_stalled_account_mail_does_not_keep_the_process_open_after_the_grace_period() -> Result<()>
{
    use crate::{UuidKey, auth::Accounts, mail::Mailer};
    let started = Arc::new(Notify::new());
    let signal = started.clone();
    let mailer = Mailer::provider(move |_| {
        signal.notify_one();
        std::future::pending()
    });
    let dir = tempfile::tempdir()?;
    let project = App::new("Mail")
        .origin("https://example.test")
        .api_only()
        .accounts(
            Accounts::username()
                .reset_url("/recover")
                .mailer(mailer.clone()),
        )
        .shutdown_timeout(Duration::from_millis(25))
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    let owner = auth
        .create_user("Reader", &UuidKey::<()>::new_v4()?.to_string())
        .await?;
    auth.set_verified_email(owner.id, "test@example.test")
        .await?;
    auth.request_reset("Reader").await?;
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let result = timeout(
        WATCHDOG,
        app.serve_with_shutdown(socket, started.notified()),
    )
    .await
    .map_err(|_| Error::Timeout)?;
    assert!(matches!(result, Err(Error::ShutdownTimeout)));
    timeout(WATCHDOG, async {
        while mailer.snapshot().activity.pending != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|_| Error::Timeout)?;
    assert_eq!(mailer.snapshot().activity.cancelled, 1);
    assert_eq!(mailer.snapshot().activity.attempts, 1);
    Ok(())
}
