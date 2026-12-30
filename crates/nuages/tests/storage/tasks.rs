//! The same committed command, resource and scheduler paths on each engine.
use nuages::{
    prelude::*,
    tasks::{
        Missed, Outcome, Resolution, Schedule, State, Task, TaskContext, TaskInput, TaskKey,
        TaskQuery, Tasks,
    },
};
use serde_json::json;
use std::time::Duration;

const APPROVE: Action = Action::named("delivery.approve");
const EMAIL: TaskKey = TaskKey::new("delivery.email", 1);
const PROCESS: TaskKey = TaskKey::new("delivery.process", 1);
const SCOPED: TaskKey = TaskKey::new("delivery.scoped", 1);
const REVIEW: TaskKey = TaskKey::new("delivery.review", 1);
const DAILY: TaskKey = TaskKey::new("delivery.daily", 1);
const RETRY: TaskRetry =
    TaskRetry::max_attempts(2, Duration::from_secs(60), Duration::from_secs(300));

#[derive(Model)]
#[model(name = "delivery.Company", table = "delivery_company")]
struct Company {
    id: UuidKey<Self>,
    label: String,
}

#[derive(Model)]
#[model(name="delivery.Member", table="delivery_member", scope=company, unique(company, account))]
struct Member {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    company: UuidRef<Company>,
    #[column(on_delete=Restrict)]
    account: Ref<User>,
    active: bool,
    editor: bool,
}

#[derive(Model)]
#[model(name="delivery.Application", table="delivery_request", scope=company, audit=Required)]
#[schema(fields(id, title, approved(read_only), version))]
struct Request {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    company: UuidRef<Company>,
    title: String,
    #[column(default = false)]
    approved: bool,
    version: Revision,
}

impl Policy for Request {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(Actor::is_staff) {
            Filter::all()
        } else {
            Filter::none()
        }
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(Self::can_create) {
            fields.hide(Self::TITLE);
        }
        fields
    }
    fn can_create(actor: &Actor) -> bool {
        actor.organization_role::<Company>() == Some("editor")
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        action == APPROVE && !self.approved && Self::can_create(actor)
    }
}

async fn deliver(ctx: TaskContext) -> Outcome {
    // There is only one connection. Reopening a snapshot after a read also
    // proves the worker and the previous read released their connections.
    let Ok((actor, record, Some(address))) = ctx.verified_resource::<Request>().await else {
        return Outcome::Stop;
    };
    if actor.organization::<Company>() == Some(record.company.id())
        && record.approved
        && address == "current@example.test"
        && matches!(ctx.verified_email().await, Ok(Some(actual)) if actual == address)
        && matches!(ctx.command().await, Err(Error::Forbidden))
    {
        Outcome::Done
    } else {
        Outcome::Stop
    }
}

async fn process(ctx: TaskContext) -> Outcome {
    let TaskInput::Command { object, model, .. } = ctx.input() else {
        return Outcome::Stop;
    };
    let id = UuidKey::<Company>::from_object_id(*object).unwrap();
    if Company::get(id).await.is_err() {
        return Outcome::Stop;
    }
    let Ok(mut command) = ctx.command().await else {
        return Outcome::Stop;
    };
    if model == Company::NAME
        && Some(command.request_id()) == ctx.request_id()
        && command
            .get(&QuerySet::<Company>::new(Filter::all()), id)
            .await
            .is_ok()
        && command.commit().await.is_ok()
    {
        Outcome::Done
    } else {
        Outcome::Stop
    }
}

fn definition(url: Option<&str>, process_key: TaskKey) -> Result<App> {
    let app = App::new("Delivery")
        .api_only()
        .accounts(Accounts::username())
        .commands()
        .connections(1);
    let app = if let Some(url) = url {
        app.database_url(url)
    } else {
        app
    };
    Ok(app
        .model::<Company>()
        .model::<Member>()
        .mount(
            Resource::<Request>::new()
                .name("delivery.requests")
                .api("/companies/{org}/requests/")
                .membership(Request::COMPANY, Member::ACCOUNT, Member::ACTIVE, |m| {
                    Some(if m.editor { "editor" } else { "reader" })
                })
                .action(APPROVE, "approve", |_| {
                    Ok(vec![Request::APPROVED.set(true)])
                })
                .notify(APPROVE)
                .enqueue(APPROVE, EMAIL),
        )
        .task(Task::external(EMAIL, RETRY, deliver))
        .task(Task::idempotent(process_key, RETRY, process))
        .task(Task::idempotent(SCOPED, RETRY, |ctx| async move {
            if matches!(ctx.command().await, Err(Error::Forbidden))
                && matches!(Company::count().await, Err(Error::Forbidden))
                && let Ok((command, member)) = ctx
                    .member_command::<Company, Member, User>(Member::ACCOUNT, Member::ACTIVE)
                    .await
                && member.editor
                && command.organization() == Some((Company::TABLE, member.company.id().into()))
                && command.rollback().await.is_ok()
            {
                Outcome::Done
            } else {
                Outcome::Stop
            }
        }))
        .task(Task::external(REVIEW, RETRY, |_| async {
            Outcome::Unknown
        }))
        .task(Task::idempotent(DAILY, RETRY, |ctx| async move {
            if matches!(ctx.command().await, Err(Error::Forbidden))
                && Company::count().await.is_ok()
                && let Ok(tx) = ctx.transaction().await
                && tx.rollback().await.is_ok()
            {
                Outcome::Done
            } else {
                Outcome::Stop
            }
        }))
        .schedule(
            Schedule::daily(
                "nightly",
                DAILY,
                "Asia/Seoul",
                "00:00".parse()?,
                Missed::Latest,
            )
            .starting("2000-01-01".parse()?),
        ))
}

async fn service(app: &Application, actor: &Actor, company: UuidKey<Company>) -> Result<String> {
    let tasks = app.tasks();
    let key = actor.key_for::<User>().unwrap();
    let mut cmd = app.command(key).await?;
    cmd.record(company, "checked", &[], 1, true).await?;
    cmd.enqueue(PROCESS, company, 1).await?;
    cmd.rollback().await?;
    let mut cmd = app.command(key).await?;
    let inner = cmd
        .savepoint(async |part| -> Result<()> {
            part.enqueue(PROCESS, company, 1).await?;
            Err(Error::Forbidden)
        })
        .await;
    assert!(matches!(inner, Err(Error::Forbidden)));
    cmd.commit().await?;
    assert!(tasks.list().await?.is_empty());
    let mut cmd = app.command(key).await?;
    cmd.record(company, "checked", &[], 1, true).await?;
    assert!(matches!(
        cmd.enqueue(TaskKey::new("missing", 1), company, 1).await,
        Err(Error::Schema(_))
    ));
    assert!(matches!(cmd.commit().await, Err(Error::Storage)));
    assert!(app.audit_key(Company::NAME, company).await?.is_empty());
    assert!(!app.jobs().unwrap().deliver_one().await?);
    let mut cmd = app.command(key).await?;
    cmd.record(company, "checked", &[], 1, false).await?;
    let id = cmd.enqueue(PROCESS, company, 1).await?;
    assert_eq!(cmd.enqueue(PROCESS, company, 1).await?, id);
    cmd.commit().await?;
    assert_eq!(
        tasks.get(&id).await?.request_id.as_ref(),
        Some(&app.audit_key(Company::NAME, company).await?[0].request_id)
    );
    let mut cmd = app.command(key).await?;
    let repeated = cmd.request_id().to_owned();
    assert_eq!(cmd.enqueue(PROCESS, company, 1).await?, id);
    cmd.commit().await?;
    assert_eq!(tasks.list().await?.len(), 1);
    // A duplicate publication remains correlated with the original request.
    let other = tasks
        .page(TaskQuery::default().request_id(&repeated), 1)
        .await?;
    assert!(other.items.is_empty() && other.next.is_none());
    Ok(id)
}

async fn reconcile(app: &Application, actor: &Actor, company: UuidKey<Company>) -> Result<()> {
    let tasks = app.tasks();
    let mut cmd = app.command(actor.key_for::<User>().unwrap()).await?;
    let id = cmd.enqueue(REVIEW, company, 1).await?;
    cmd.commit().await?;
    let queued = tasks.get(&id).await?;
    tasks.stop(&queued).await?;
    assert!(!tasks.run_one().await?);
    tasks.replay(&tasks.get(&id).await?).await?;
    assert!(matches!(
        tasks.stop(&queued).await,
        Err(Error::StaleVersion)
    ));
    assert!(tasks.run_one().await?);
    let uncertain = tasks.get(&id).await?;
    assert_eq!(uncertain.state, State::Unknown);
    let filter = TaskQuery::default()
        .state(State::Unknown)
        .request_id(uncertain.request_id.as_deref().unwrap());
    let pending = tasks.page(filter, 1).await?;
    assert_eq!(pending.items.len(), 1);
    assert_eq!(pending.items[0].id, id);
    assert_eq!(pending.items[0].version, REVIEW.version);
    assert!(pending.next.is_none());
    assert!(tasks.replay(&uncertain).await.is_err());
    assert!(!tasks.run_one().await?);
    tasks.resolve(&uncertain, Resolution::NotDelivered).await?;
    assert!(tasks.page(filter, 1).await?.items.is_empty());
    tasks.replay(&tasks.get(&id).await?).await?;
    assert!(tasks.run_one().await?);
    assert!(matches!(
        tasks.resolve(&uncertain, Resolution::Delivered).await,
        Err(Error::StaleVersion)
    ));
    tasks
        .resolve(&tasks.get(&id).await?, Resolution::Delivered)
        .await?;
    assert_eq!(tasks.get(&id).await?.state, State::Done);
    let history = tasks.history(&id).await?;
    assert_eq!(
        history.iter().filter(|e| e.state == State::Running).count(),
        2
    );
    assert_eq!(history.last().unwrap().reason, "confirmed_delivery");
    Ok(())
}

async fn resource(
    app: &Application,
    actor: &Actor,
    password: &str,
    company: UuidKey<Company>,
) -> Result<()> {
    let auth = app.auth()?;
    let tasks = app.tasks();
    let mut user = app.client();
    user.post_json(
        "/api/auth/login/",
        json!({"username":actor.username,"password":password}),
    )
    .await?
    .expect_status(200);
    let path = format!("/companies/{company}/requests/");
    let row = user
        .post_json(&path, json!({"title":"private body"}))
        .await?
        .expect_status(201)
        .json()?;
    let id: UuidKey<Request> = row["id"].as_str().unwrap().parse()?;
    let approve = format!("{path}{id}/approve/");
    user.post_json(&approve, json!({"version":2}))
        .await?
        .expect_status(409);
    assert!(
        tasks
            .list()
            .await?
            .iter()
            .all(|record| record.name != EMAIL.name)
    );
    user.post_json(&approve, json!({"version":1}))
        .await?
        .expect_status(200);
    let receipt = tasks
        .list()
        .await?
        .into_iter()
        .find(|record| record.name == EMAIL.name)
        .unwrap();
    let history = app.audit_key("delivery.requests", id).await?;
    assert_eq!(history.len(), 2);
    assert_eq!(
        receipt.request_id.as_deref(),
        Some(history[1].request_id.as_str())
    );
    assert!(!serde_json::to_string(&receipt.input)?.contains("private body"));
    let notices = app.jobs().unwrap();
    assert!(notices.deliver_one().await?);
    assert_eq!(notices.notifications().await?[0].object_id, id.to_string());
    let member = |active, editor| async move {
        let mut tx = app.transaction().await?;
        tx.scope(company)?;
        let changed = tx
            .update_where(
                &QuerySet::<Member>::new(Filter::all()),
                vec![Member::ACTIVE.set(active), Member::EDITOR.set(editor)],
            )
            .await?;
        assert_eq!(changed, 1);
        tx.commit().await
    };
    auth.set_verified_email(actor.id, "current@example.test")
        .await?;
    member(false, true).await?;
    assert!(tasks.run_one().await?);
    let stopped = tasks.get(&receipt.id).await?;
    assert_eq!(stopped.state, State::Stopped);
    member(true, false).await?;
    tasks.replay(&stopped).await?;
    assert!(tasks.run_one().await?);
    let stopped = tasks.get(&receipt.id).await?;
    assert_eq!(stopped.state, State::Stopped);
    member(true, true).await?;
    auth.set_active(actor.id, false).await?;
    tasks.replay(&stopped).await?;
    assert!(tasks.run_one().await?);
    let stopped = tasks.get(&receipt.id).await?;
    assert_eq!(stopped.state, State::Stopped);
    auth.set_active(actor.id, true).await?;
    auth.set_staff(actor.id, false).await?;
    tasks.replay(&stopped).await?;
    assert!(tasks.run_one().await?);
    let stopped = tasks.get(&receipt.id).await?;
    assert_eq!(stopped.state, State::Stopped);
    auth.set_staff(actor.id, true).await?;
    // The committed event survives an expired session, but the account and
    // membership are read again and delivery uses today's verified address.
    tasks.replay(&stopped).await?;
    assert!(tasks.run_one().await?);
    assert_eq!(tasks.get(&receipt.id).await?.state, State::Done);
    assert_eq!(app.audit_key("delivery.requests", id).await?.len(), 2);
    assert_eq!(notices.notifications().await?.len(), 1);

    let mut cmd = app.command(actor.key_for::<User>().unwrap()).await?;
    let access = cmd
        .membership(company, Member::ACCOUNT, Member::ACTIVE)
        .await?;
    let scoped = cmd.enqueue(SCOPED, access.id, 1).await?;
    cmd.commit().await?;
    member(false, true).await?;
    assert!(tasks.run_one().await?);
    let stopped = tasks.get(&scoped).await?;
    assert_eq!(stopped.state, State::Stopped);
    member(true, true).await?;
    tasks.replay(&stopped).await?;
    assert!(tasks.run_one().await?);
    assert_eq!(tasks.get(&scoped).await?.state, State::Done);
    Ok(())
}

async fn operator(app: &Application) -> Result<(Actor, String, UuidKey<Company>)> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user("task_operator", &password).await?;
    app.auth()?.set_staff(actor.id, true).await?;
    app.auth()?
        .set_verified_email(actor.id, "initial@example.test")
        .await?;
    let mut tx = app.transaction().await?;
    let company = tx.insert(vec![Company::LABEL.set("A".into())]).await?.id;
    tx.scope(company)?;
    tx.insert(vec![
        Member::ACCOUNT.set(Ref::new(actor.key_for::<User>().unwrap())),
        Member::EDITOR.set(true),
        Member::ACTIVE.set(true),
    ])
    .await?;
    tx.commit().await?;
    Ok((actor, password, company))
}

// A different release must not claim an input it cannot decode.
async fn incompatible_worker(other: &Tasks, id: &str) -> Result<()> {
    let pending = other.backlog().await?;
    assert_eq!((pending.queued, pending.due), (1, 1));
    assert!(pending.oldest_due_secs.is_some());
    assert!(!other.run_one().await?);
    let old = other.get(id).await?;
    assert_eq!(old.attempts, 0);
    let query = TaskQuery::default()
        .state(State::Queued)
        .request_id(old.request_id.as_deref().unwrap());
    let page = other.page(query, 1).await?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, id);
    assert_eq!(page.items[0].version, PROCESS.version);
    assert_eq!(page.items[0].generation, 0);
    assert!(page.next.is_none());
    Ok(())
}

fn run(url: Option<String>) -> Result<()> {
    let runtime = super::scenario_runtime()?;
    let dir = tempfile::tempdir()?;
    let project = definition(url.as_deref(), PROCESS)?.project(dir.path())?;
    project.migrations().make()?;
    runtime.block_on(project.migration_command("apply"))?;
    let app = runtime.block_on(project.start())?;
    let (actor, password, company) = runtime.block_on(operator(&app))?;
    let id = runtime.block_on(service(&app, &actor, company))?;
    runtime.block_on(app.close());

    let other = definition(url.as_deref(), TaskKey::new(PROCESS.name, 2))?.project(dir.path())?;
    let other = runtime.block_on(other.start())?;
    runtime.block_on(incompatible_worker(&other.tasks(), &id))?;
    let app = runtime.block_on(project.start())?;
    let peer = runtime.block_on(project.start())?;
    let (a, b) = (app.tasks(), peer.tasks());
    runtime.block_on(concurrent_claim(&a, &b, &id))?;
    runtime.block_on(reconcile(&app, &actor, company))?;
    runtime.block_on(resource(&app, &actor, &password, company))?;
    runtime.block_on(daily_schedule(&a, &b, &other.tasks()))?;
    runtime.block_on(standalone_jobs(&a, &b))?;
    runtime.block_on(inspect(&a))?;
    runtime.block_on(other.close());
    runtime.block_on(peer.close());
    runtime.block_on(app.close());
    Ok(())
}

// Isolate the three joins so their debug polling frames don't overlap
// with the command, resource and scheduler calls on one thread's stack.
async fn concurrent_claim(a: &Tasks, b: &Tasks, id: &str) -> Result<()> {
    let (left, right) = tokio::join!(a.run_one(), b.run_one());
    assert_ne!(left?, right?);
    assert_eq!(a.get(id).await?.state, State::Done);
    assert_eq!(a.history(id).await?.len(), 3);
    Ok(())
}

async fn daily_schedule(a: &Tasks, b: &Tasks, other: &Tasks) -> Result<()> {
    let (left, right) = tokio::join!(a.schedule_due(), b.schedule_due());
    assert_eq!(left? + right?, 1);
    assert_eq!(other.schedule_due().await?, 0);
    assert!(a.run_one().await?);
    assert!(!b.run_one().await?);
    assert_eq!(
        a.list()
            .await?
            .iter()
            .filter(|record| record.name == DAILY.name && record.state == State::Done)
            .count(),
        1
    );
    Ok(())
}

async fn standalone_jobs(a: &Tasks, b: &Tasks) -> Result<()> {
    let later = "2100-01-01T00:00:00.500Z".parse::<UtcDateTime>()?;
    let (lhs, rhs) = tokio::join!(
        a.enqueue_at(DAILY, "archive-1", later),
        b.enqueue_at(DAILY, "archive-1", later)
    );
    let scheduled = lhs?;
    assert_eq!(scheduled, rhs?);
    assert_eq!(a.get(&scheduled).await?.ready_at, 4102444801);
    assert!(matches!(
        a.enqueue(DAILY, "archive-1").await,
        Err(Error::Conflict("task_identity_conflict"))
    ));
    a.stop(&a.get(&scheduled).await?).await?;
    b.replay(&b.get(&scheduled).await?).await?;
    assert!(!a.run_one().await?);
    let immediate = a.enqueue(DAILY, "archive-2").await?;
    assert!(b.run_one().await?);
    assert_eq!(a.get(&immediate).await?.state, State::Done);
    assert_eq!(b.enqueue(DAILY, "archive-2").await?, immediate);
    let pending = b.backlog().await?;
    assert_eq!((pending.queued, pending.due), (1, 0));
    assert!(pending.oldest_due_secs.is_none());
    assert!(!b.run_one().await?);
    Ok(())
}

async fn inspect(tasks: &Tasks) -> Result<()> {
    let expected = tasks.list().await?;
    assert!(expected.len() > 2);
    let mut next: Option<String> = None;
    let mut ids = vec![];
    loop {
        let mut query = TaskQuery::default();
        if let Some(token) = next.as_deref() {
            query = query.after(token);
            assert!(tasks.page(query.state(State::Done), 2).await.is_err());
        }
        let page = tasks.page(query, 2).await?;
        assert!(!page.items.is_empty() && page.items.len() <= 2);
        let encoded = serde_json::to_string(&page.items)?;
        assert!(!encoded.contains("archive-") && !encoded.contains("delivery_company"));
        assert!(!encoded.contains("input") && !encoded.contains("task_operator"));
        ids.extend(page.items.into_iter().map(|r| r.id));
        next = page.next;
        if next.is_none() {
            break;
        }
    }
    assert_eq!(
        ids,
        expected.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
    );

    // Whole-second DB times are filtered with a half-open creation interval.
    // A scheduled job created now must not be filtered by its future ready_at.
    let queued = expected.iter().find(|r| r.state == State::Queued).unwrap();
    let instant = |extra: i64| -> Result<UtcDateTime> {
        jiff::Timestamp::from_microsecond(queued.created_at * 1_000_000 + extra)
            .unwrap()
            .to_string()
            .parse()
    };
    let start = instant(0)?;
    let end = instant(1)?;
    let query = TaskQuery::default().state(State::Queued);
    let page = tasks.page(query.since(start).until(end), 1).await?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, queued.id);
    assert_eq!(page.items[0].created_at, queued.created_at);
    assert_eq!(page.items[0].ready_at, 4102444801);
    assert!(page.items[0].request_id.is_none());
    assert!(tasks.page(query.until(start), 1).await?.items.is_empty());
    assert!(tasks.page(query.since(end), 1).await?.items.is_empty());
    assert!(tasks.page(query.since(end).until(start), 1).await.is_err());
    assert!(tasks.page(query.after("bad"), 1).await.is_err());
    assert!(tasks.page(query.request_id("bad"), 1).await.is_err());
    assert!(tasks.page(query, 0).await.is_err());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[test]
fn on_local_sqlite() -> Result<()> {
    run(None)
}

#[test]
#[ignore = "use ./db test with an isolated database"]
fn on_isolated_database() -> Result<()> {
    run(Some(super::isolated::database_url()?))
}
