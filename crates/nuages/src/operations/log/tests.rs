use crate::prelude::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tracing::field::{Field as TraceField, Visit};
use tracing_subscriber::{filter::filter_fn, prelude::*};

type Record = BTreeMap<String, String>;
#[derive(Default)]
struct Fields(Record);
impl Visit for Fields {
    fn record_str(&mut self, field: &TraceField, value: &str) {
        self.0.insert(field.name().into(), value.into());
    }
    fn record_debug(&mut self, field: &TraceField, value: &dyn std::fmt::Debug) {
        self.0.insert(field.name().into(), format!("{value:?}"));
    }
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<Record>>>);
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Capture {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
}
impl Capture {
    fn take(&self) -> Vec<Record> {
        let records = std::mem::take(&mut *self.0.lock().unwrap());
        for item in &records {
            assert!(
                item.values()
                    .all(|text| text.len() <= 128 && !text.contains("sentinel"))
            );
        }
        records
    }
    fn one(&self) -> Record {
        let mut records = self.take();
        assert_eq!(records.len(), 1);
        records.pop().unwrap()
    }
}

#[derive(Model)]
#[model(name = "log.Note", table = "log_note")]
struct Note {
    id: Key<Self>,
    title: String,
}

#[cfg(feature = "html")]
fn queue(app: App) -> App {
    #[derive(Model)]
    #[model(name = "log.Task", table = "log_task")]
    #[schema(fields(id, closed, version))]
    struct Task {
        id: Key<Self>,
        #[column(default = false)]
        closed: bool,
        version: Revision,
    }
    impl Policy for Task {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
        fn can_create(actor: &Actor) -> bool {
            actor.is_staff()
        }
        fn can_admin(actor: &Actor) -> bool {
            actor.is_staff()
        }
    }
    let close = Action::named("task.close");
    app.mount(
        Resource::<Task>::new()
            .api("/tasks/")
            .action(close, "close", |_| Ok(vec![Task::CLOSED.set(true)]))
            .admin(Admin::at("/queue/").bulk_action(close)),
    )
}

// Use a thread-local subscriber with the same filter as the operator CLI.
// This test never replaces a host application's global subscriber.
#[tokio::test]
async fn requests_commands_and_committed_grants_have_separate_redacted_outcomes() -> Result<()> {
    // Unit tests on other threads can reach a callsite first. Keep both
    // dispatch modes registered so tracing does not cache the interest of
    // the first thread as the interest of this thread-local subscriber.
    let _outside = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let log = Capture::default();
    let subscriber = tracing_subscriber::registry()
        .with(filter_fn(crate::commands::operator_event))
        .with(log.clone());
    let _guard = tracing::subscriber::set_default(subscriber);
    let root = tempfile::tempdir()?;
    let denial = Route::get(
        "notes.review",
        "/review/{item}/",
        || json!({}),
        |ctx| async move {
            let _command = ctx.command().await?;
            Err(Error::Forbidden)
        },
    )
    .query("reason");
    let conflict = Route::get(
        &"sentinel".repeat(24),
        "/conflict/",
        || json!({}),
        |_| async { Err(Error::Conflict("sentinel-conflict")) },
    );
    let backend = Route::get(
        "notes.backend",
        "/backend/",
        || json!({}),
        |_| async { Err(Error::Io(std::io::Error::other("sentinel-detail"))) },
    );
    let app = App::new("Operator")
        .accounts(Accounts::username())
        .commands()
        .model::<Note>()
        .route(denial)
        .route(conflict)
        .route(backend);
    #[cfg(feature = "html")]
    let app = queue(app);
    let project = app.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    let password = format!("sentinel-{}", UuidKey::<()>::new_v4()?);
    let actor = auth.create_user("sentinel-user", &password).await?;
    let key = actor.key_for::<User>().unwrap();
    changes(&app, &actor, &log).await?;
    local(&app, key, &log).await?;
    requests(&app, &password, &log).await?;
    auth.revoke_all(actor.id).await?;
    assert_eq!(log.one()["action"], "sessions.revoked");
    auth.set_active(actor.id, false).await?;
    assert_eq!(log.one()["action"], "user.suspended");
    assert!(matches!(app.command(key).await, Err(Error::LoginRequired)));
    assert_eq!(log.one()["outcome"], "denied");
    app.close().await;
    Ok(())
}

async fn changes(app: &Application, actor: &Actor, log: &Capture) -> Result<()> {
    let auth = app.auth()?;
    let group = "sentinel-group";
    let permission = "sentinel-action";
    // The permission is staged before looking up the missing staff member.
    assert!(
        auth.provision_staff(i64::MAX, group, permission)
            .await
            .is_err()
    );
    assert!(log.take().is_empty());
    auth.provision_staff(actor.id, group, permission).await?;
    auth.provision_staff(actor.id, group, permission).await?;
    let entries = log.take();
    assert_eq!(entries.len(), 3);
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT operation_id, action FROM nuages_account_audit",
    )
    .fetch_all(app.state.pool.sqlite())
    .await?;
    for action in ["staff.enabled", "group.joined", "permission.granted"] {
        let event = entries.iter().find(|e| e["action"] == action).unwrap();
        assert_eq!(event["outcome"], "committed");
        assert!(rows.contains(&(event["operation_id"].clone(), action.to_owned())));
    }
    auth.set_permission(group, permission, false).await?;
    assert_eq!(log.one()["action"], "permission.revoked");
    auth.set_verified_email(actor.id, "sentinel@example.test")
        .await?;
    assert_eq!(log.one()["action"], "recovery.address_changed");

    Ok(())
}

async fn local(app: &Application, key: Key<User>, log: &Capture) -> Result<()> {
    let mut cmd = app.command(key).await?;
    let note = cmd
        .insert(vec![Note::TITLE.set("sentinel-body".into())])
        .await?;
    cmd.record(note.id, "saved", &["title"], 1, false).await?;
    cmd.commit().await?;
    app.command(key).await?.rollback().await?;
    assert!(log.take().is_empty());
    let mut failed = app.command(key).await?;
    let request_id = failed.request_id().to_owned();
    failed
        .record(note.id, "sentinel-event", &["title"], 2, true)
        .await?;
    assert!(failed.record(note.id, "", &[], 0, false).await.is_err());
    assert!(failed.commit().await.is_err());
    let event = log.one();
    assert_eq!(event["request_id"], request_id);
    assert_eq!(event["outcome"], "failed");
    assert_eq!(app.audit_key(Note::NAME, note.id).await?.len(), 1);
    drop(app.command(key).await?);
    assert_eq!(log.one()["outcome"], "incomplete");

    Ok(())
}

async fn requests(app: &Application, password: &str, log: &Capture) -> Result<()> {
    let mut client = app.client();
    client
        .raw(
            "GET",
            "/sentinel-path/?q=sentinel",
            &[
                ("authorization", "Bearer sentinel-header"),
                ("cookie", "sentinel=sentinel-cookie"),
            ],
            b"",
        )
        .await?
        .expect_status(404);
    assert_eq!(log.one()["route"], "fallback");
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"sentinel-user","password":password}),
        )
        .await?
        .expect_status(200);
    let csrf = client.csrf().await?;
    assert!(
        log.take()
            .iter()
            .all(|record| record.values().all(|v| !v.contains(&csrf)))
    );
    let denied = client
        .get("/review/123/?reason=sentinel-query")
        .await?
        .expect_status(403);
    let event = log.one();
    assert_eq!(event["request_id"], denied.header("x-request-id").unwrap());
    assert_eq!(event["outcome"], "denied");
    assert_eq!(event["route"], "notes.review");
    assert_eq!(event["code"], "forbidden");
    client.get("/conflict/").await?.expect_status(409);
    let failure = log.one();
    assert_eq!(failure["outcome"], "failed");
    assert_eq!(failure["route"], "registered");
    assert_eq!(failure["code"], "conflict");
    client.get("/backend/").await?.expect_status(500);
    assert_eq!(log.one()["outcome"], "failed");

    #[cfg(feature = "html")]
    {
        let task = client
            .post_json("/tasks/", json!({"closed":false}))
            .await?
            .expect_status(201)
            .json()?;
        assert_eq!(log.one()["outcome"], "ok");
        let selected = format!("{}:1", task["id"].as_str().unwrap());
        client
            .post_form(
                "/queue/close-selected/",
                &[("selected", &selected), ("selected", "999999:1")],
            )
            .await?
            .expect_status(303);
        let batch = log.one();
        assert_eq!(batch["outcome"], "batch_errors");
        assert_eq!(batch["denied_items"], "1");
        assert_eq!(batch["failed_items"], "1");
    }
    Ok(())
}

#[tokio::test]
async fn account_delivery_reports_only_its_disposition() -> Result<()> {
    let _outside = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let log = Capture::default();
    let subscriber = tracing_subscriber::registry()
        .with(filter_fn(crate::commands::operator_event))
        .with(log.clone());
    let _guard = tracing::subscriber::set_default(subscriber);
    let root = tempfile::tempdir()?;
    let mailer =
        crate::mail::Mailer::provider(|_| async { Err(crate::mail::DeliveryError::Unknown) });
    let project = App::new("Accounts")
        .origin("https://sentinel.example.test")
        .accounts(Accounts::username().reset_url("/sentinel").mailer(mailer))
        .api_only()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    let owner = auth
        .create_user("sentinel", &crate::UuidKey::<()>::new_v4()?.to_string())
        .await?;
    auth.set_verified_email(owner.id, "sentinel@example.test")
        .await?;
    log.take();
    auth.request_reset("sentinel").await?;
    app.close().await;
    let event = log.one();
    assert_eq!(event.len(), 2);
    assert_eq!(event["outcome"], "unknown");
    assert!(!event["message"].contains("token"));
    Ok(())
}

#[tokio::test]
async fn worker_shutdown_reports_drain_completion_or_timeout() -> Result<()> {
    use crate::tasks::{Outcome, Retry, Task, TaskKey};
    use std::time::Duration;

    let _outside = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let log = Capture::default();
    let subscriber = tracing_subscriber::registry()
        .with(filter_fn(crate::commands::operator_event))
        .with(log.clone());
    let _guard = tracing::subscriber::set_default(subscriber);

    let dir = tempfile::tempdir()?;
    let definition = || {
        App::new("sentinel").api_only().task(Task::idempotent(
            TaskKey::new("sentinel.task", 1),
            Retry::new(1, Duration::from_secs(1), Duration::from_secs(1)),
            |_| async { Outcome::Done },
        ))
    };
    let project = definition().project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let limited = definition()
        .shutdown_timeout(Duration::from_millis(25))
        .project(dir.path())?;

    for (stall, project) in [(false, project), (true, limited)] {
        let app = project.start().await?;
        // Even a worker with no active handlers can time out if an
        // independent operation still holds a connection during pool close.
        let lease = if stall {
            Some(app.state.pool.acquire().await?)
        } else {
            None
        };
        log.take();
        let result =
            tokio::time::timeout(Duration::from_secs(5), app.worker_with_shutdown(async {}))
                .await
                .map_err(|_| Error::Timeout)?;
        drop(lease);
        let events = log.take();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|r| r["action"] == "worker_shutdown"));
        assert_eq!(events[0]["outcome"], "draining");
        assert!(events[1]["elapsed_us"].parse::<u64>().is_ok());
        if stall {
            assert!(matches!(result, Err(Error::ShutdownTimeout)));
            assert_eq!(events[1]["outcome"], "failed");
            assert_eq!(events[1]["code"], "shutdown_timeout");
        } else {
            result?;
            assert_eq!(events[1]["outcome"], "drained");
            assert!(!events[1].contains_key("code"));
        }
    }
    Ok(())
}
