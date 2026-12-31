//! A report reads available seats and counts arrivals in separate queries.
//! Pause the real handler to commit a new arrival, without timing assumptions.
use nuages::{Client, TestResponse, prelude::*};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;

#[derive(Model)]
#[model(name = "snap.Room", table = "snap_room")]
struct Room {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    owner: Ref<User>,
    #[column(min = 0)]
    remaining: i64,
}

#[derive(Model)]
#[model(name = "snap.Visit", table = "snap_visit", scope = room)]
struct Visit {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    room: Ref<Room>,
    present: bool,
}

#[derive(Model)]
#[model(name = "snap.Notice", table = "snap_notice")]
#[schema(fields(id, published, version))]
struct Notice {
    id: Key<Self>,
    published: bool,
    version: Revision,
}

impl Policy for Notice {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(Self::can_create) {
            Filter::all()
        } else {
            Filter::none()
        }
    }

    fn can_create(actor: &Actor) -> bool {
        actor.can(VIEW)
    }
}

const NOTICES: &str = "/snapshot-notices/";
const VIEW: &str = "snap.view";
const GROUP: &str = "snap.staff";
const PATH: &str = "/snapshots/{room}/";

fn arrivals() -> QuerySet<Visit> {
    QuerySet::new(Visit::PRESENT.eq(true))
}

#[derive(Default)]
pub(super) struct Gate {
    reached: Notify,
    resume: Notify,
}

impl Gate {
    async fn pause(&self) {
        self.reached.notify_one();
        self.resume.notified().await;
    }

    async fn during(
        &self,
        client: &mut Client,
        path: &str,
        change: impl Future<Output = Result<()>>,
    ) -> Result<TestResponse> {
        let mut request = std::pin::pin!(client.get(path));
        tokio::select! {
            _ = self.reached.notified() => {}
            early = &mut request => panic!("request completed before the gate: {early:?}"),
        }
        change.await?;
        self.resume.notify_one();
        request.await
    }
}

pub(super) fn register(app: App) -> (App, Arc<Gate>) {
    let gate = Arc::new(Gate::default());
    let pause = gate.clone();
    let view = Route::get(
        "snap.report",
        PATH,
        || json!({"type":"object"}),
        move |ctx| report(ctx, pause.clone()),
    )
    .query("mode");
    // POST would ordinarily permit writes. A snapshot explicitly opts out.
    let preview = Route::post(
        "snap.preview",
        PATH,
        || json!({"type":"object"}),
        || json!({"type":"boolean"}),
        |ctx| async move {
            // An error must close the first lease before another read can start.
            let stopped: Result<()> = ctx.read(async { Err(Error::Forbidden) }).await;
            assert!(matches!(stopped, Err(Error::Forbidden)));
            ctx.read(async {
                let room = Command::with(async |cmd| authorize(&ctx, cmd).await).await?;
                assert_eq!(Room::get(room.id).await?.id, room.id);
                assert_eq!(arrivals().count().await?, 1);
                assert!(matches!(Notice::count().await, Err(Error::Forbidden)));
                assert!(matches!(
                    Room::query().update_where(|r| r.remaining.set(0)).await,
                    Err(Error::Forbidden)
                ));
                assert!(matches!(
                    Room::for_update().get(room.id).await,
                    Err(Error::Forbidden)
                ));
                assert!(matches!(ctx.snapshot().await, Err(Error::Schema(_))));
                assert!(matches!(
                    retry_atomic(Retry::new(1), async || Ok(())).await,
                    Err(Error::Schema(_))
                ));
                Ok(())
            })
            .await?;
            ctx.read_with(async |cmd| {
                let room = authorize(&ctx, cmd).await?;
                assert!(cmd.is_read_only());
                assert!(matches!(ctx.snapshot().await, Err(Error::Schema(_))));
                assert!(matches!(Room::count().await, Err(Error::Schema(_))));
                assert!(matches!(
                    cmd.lock(&QuerySet::<Room>::new(Filter::all()), room.id)
                        .await,
                    Err(Error::Forbidden)
                ));
                assert!(matches!(
                    cmd.insert(vec![Visit::PRESENT.set(true)]).await,
                    Err(Error::Forbidden)
                ));
                assert!(matches!(
                    cmd.record(room.id, "visit", &[], 1, true).await,
                    Err(Error::Forbidden)
                ));
                assert!(matches!(cmd.after_commit(|| {}), Err(Error::Forbidden)));
                Ok(())
            })
            .await?;
            ctx.json(true)
        },
    );
    (
        app.commands()
            .model::<Room>()
            .model::<Visit>()
            .mount(Resource::<Notice>::new().api(NOTICES))
            .route(view)
            .route(preview),
        gate,
    )
}

async fn authorize(ctx: &Context, cmd: &mut Command) -> Result<Room> {
    assert_eq!(cmd.request_id(), ctx.request_id());
    if !cmd.actor().can(VIEW) {
        return Err(Error::Forbidden);
    }
    let id = ctx.path_key::<Room>("room")?;
    let room = cmd.get(&QuerySet::<Room>::new(Filter::all()), id).await?;
    if cmd.actor().key_for::<User>() != Some(room.owner.id()) {
        return Err(Error::Forbidden);
    }
    assert!(matches!(
        cmd.count(&arrivals()).await,
        Err(Error::Forbidden)
    ));
    cmd.scope(id)?;
    Ok(room)
}

async fn report(ctx: Context, gate: Arc<Gate>) -> Result<Response> {
    let mode = ctx.query::<&str>("mode")?;
    if mode == Some("revoke") {
        // The middleware has seen a valid session. Revoke it before the
        // command borrows a connection and establishes its own read view.
        gate.pause().await;
    }
    if mode == Some("ambient") {
        let room = ctx
            .read(async {
                let room = Command::with(async |cmd| authorize(&ctx, cmd).await).await?;
                gate.pause().await;
                let present = arrivals().count().await?;
                Ok(totals(Room::get(room.id).await?.remaining, present))
            })
            .await?;
        return ctx.json(room);
    }
    if mode == Some("model") {
        assert!(matches!(
            retry_atomic(Retry::new(1), async || Ok(())).await,
            Err(Error::Forbidden)
        ));
        let actor = ctx.require_user()?;
        let id = ctx.path_key::<Room>("room")?;
        let room = atomic(async {
            assert!(matches!(ctx.command().await, Err(Error::Schema(_))));
            assert!(matches!(ctx.snapshot().await, Err(Error::Schema(_))));
            Room::get(id).await
        })
        .await?;
        if !actor.can(VIEW) || actor.key_for::<User>() != Some(room.owner.id()) {
            return Err(Error::Forbidden);
        }
        assert!(matches!(
            Room::query().delete(id, None).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(Notice::count().await, Err(Error::Forbidden)));
        assert!(matches!(Visit::count().await, Err(Error::Forbidden)));
        return ctx.json(json!({"remaining":room.remaining}));
    }
    let budget = if mode == Some("expired") {
        Deadline::after(Duration::ZERO)?
    } else {
        Deadline::cancellable()
    };
    let mut cmd = match mode {
        Some("ordinary") => ctx.command().await?,
        Some("snapshot" | "cancel" | "expired") => ctx.snapshot_with(&budget).await?,
        _ => ctx.snapshot().await?,
    };
    assert!(cmd.is_read_only());
    let room = authorize(&ctx, &mut cmd).await?;
    if matches!(mode, Some("snapshot" | "ordinary")) {
        gate.pause().await;
    }
    if mode == Some("cancel") {
        budget.cancel();
    }
    let present = cmd.count(&arrivals()).await?;
    cmd.commit().await?;
    ctx.json(totals(room.remaining, present))
}

fn totals(remaining: i64, present: i64) -> Value {
    json!({"remaining":remaining, "present":present})
}

async fn admit(app: &Application, id: Key<Room>) -> Result<()> {
    let mut tx = app.transaction().await?;
    let rooms = QuerySet::<Room>::new(Filter::all());
    let room = tx.lock(&rooms, id).await?;
    tx.update(
        &rooms,
        id,
        None,
        vec![Room::REMAINING.set(room.remaining - 1)],
    )
    .await?;
    tx.scope(id)?;
    tx.insert(vec![Visit::PRESENT.set(true)]).await?;
    tx.commit().await
}

async fn local(app: &Application, room: Key<Room>) -> Result<()> {
    let mut view = app.snapshot().await?;
    assert!(view.is_read_only());
    // A trusted local snapshot has no session read to establish its view.
    // It must be fixed even before this first caller-initiated query.
    admit(app, room).await?;
    view.scope(room)?;
    assert_eq!(view.count(&arrivals()).await?, 0);
    view.rollback().await?;

    let budget = Deadline::cancellable();
    let mut view = app.snapshot_with(&budget).await?;
    view.scope(room)?;
    assert_eq!(view.count(&arrivals()).await?, 1);
    budget.cancel();
    assert!(matches!(
        view.count(&arrivals()).await,
        Err(Error::Cancelled)
    ));
    assert!(matches!(view.commit().await, Err(Error::Cancelled)));
    // Returning an unused snapshot also releases its transaction.
    drop(app.snapshot().await?);
    app.transaction().await?.rollback().await
}

// A second connection commits a published notice between the two reads of
// the CLI report. The report must not lock the writer or count the new row.
async fn operator_counts(app: &Application, key: Key<User>, writer: &mut Client) -> Result<()> {
    let budget = Deadline::cancellable();
    let mut report = app.snapshot_for_with(key, &budget).await?;
    assert!(report.is_read_only());
    assert_eq!(report.actor().key_for::<User>(), Some(key));
    assert!(report.actor().can(VIEW));
    let total = report.resource::<Notice>(Notice::NAME)?.count().await?;
    assert_eq!(total, 0);
    writer
        .post_json(NOTICES, json!({"published":true}))
        .await?
        .expect_status(201);
    let published = report
        .resource::<Notice>(Notice::NAME)?
        .filter_expr(Notice::PUBLISHED.eq(true))
        .count()
        .await?;
    assert_eq!(published, 0);
    assert!(matches!(
        report.insert(vec![Room::REMAINING.set(1)]).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(report.after_commit(|| {}), Err(Error::Forbidden)));
    report.commit().await?;

    let mut next = app.snapshot_for_with(key, &budget).await?;
    assert_eq!(next.resource::<Notice>(Notice::NAME)?.count().await?, 1);
    budget.cancel();
    assert!(matches!(next.commit().await, Err(Error::Cancelled)));
    assert!(matches!(
        app.snapshot_for_with(key, &budget).await,
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        app.snapshot_for(Key::<Room>::new(key.get())?).await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

async fn login(app: &Application, user: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":user, "password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

pub(super) async fn exercise(app: &Application, gate: Arc<Gate>, sqlite: bool) -> Result<()> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let auth = app.auth()?;
    let owner = auth.create_user("snap_owner", &password).await?;
    let visitor = auth.create_user("snap_visitor", &password).await?;
    auth.provision_staff(owner.id, GROUP, VIEW).await?;

    let values = |actor: &Actor| {
        vec![
            Room::OWNER.set(Ref::new(actor.key_for::<User>().unwrap())),
            Room::REMAINING.set(5),
        ]
    };
    let mut tx = app.transaction().await?;
    let room = tx.insert(values(&owner)).await?.id;
    let other = tx.insert(values(&visitor)).await?.id;
    tx.commit().await?;
    admit(app, other).await?;
    local(app, room).await?;

    let path = format!("/snapshots/{room}/");
    app.client().get(&path).await?.expect_status(401);
    let mut visitor = login(app, "snap_visitor", &password).await?;
    visitor.get(&path).await?.expect_status(403);
    let mut client = login(app, "snap_owner", &password).await?;
    client
        .get(&format!("/snapshots/{other}/"))
        .await?
        .expect_status(403);
    let implicit = format!("{path}?mode=model");
    app.client().get(&implicit).await?.expect_status(401);
    visitor.get(&implicit).await?.expect_status(403);
    assert_eq!(
        client.get(&implicit).await?.expect_status(200).json()?,
        json!({"remaining":4})
    );
    client.post_json(&path, json!({})).await?.expect_status(200);
    assert!(app.audit(Room::NAME, room.get()).await?.is_empty());

    let result = gate
        .during(
            &mut client,
            &format!("{path}?mode=snapshot"),
            admit(app, room),
        )
        .await?;
    assert_eq!(result.expect_status(200).json()?, totals(4, 1));
    assert_eq!(
        client.get(&path).await?.expect_status(200).json()?,
        totals(3, 2)
    );
    for (mode, code) in [
        ("expired", "request_timeout"),
        ("cancel", "request_cancelled"),
    ] {
        let response = client
            .get(&format!("{path}?mode={mode}"))
            .await?
            .expect_status(408);
        assert_eq!(response.json()?["code"], code);
    }

    // Ordinary server transactions remain READ COMMITTED. SQLite WAL
    // continues to provide its normal transaction-wide read view.
    let result = gate
        .during(
            &mut client,
            &format!("{path}?mode=ordinary"),
            admit(app, room),
        )
        .await?;
    assert_eq!(
        result.expect_status(200).json()?,
        totals(3, if sqlite { 2 } else { 3 })
    );
    assert_eq!(
        client.get(&path).await?.expect_status(200).json()?,
        totals(2, 3)
    );

    // The regular model terminals observe the same pinned view while a
    // second connection changes the room and its scoped visits.
    let result = gate
        .during(
            &mut client,
            &format!("{path}?mode=ambient"),
            admit(app, room),
        )
        .await?;
    assert_eq!(result.expect_status(200).json()?, totals(2, 3));
    assert_eq!(
        client.get(&path).await?.expect_status(200).json()?,
        totals(1, 4)
    );

    let key = owner.key_for::<User>().unwrap();
    operator_counts(app, key, &mut client).await?;
    let mut before = app.snapshot_for(key).await?;
    gate.during(
        &mut client,
        &format!("{path}?mode=revoke"),
        auth.set_permission(GROUP, VIEW, false),
    )
    .await?
    .expect_status(401);
    let mut fresh = login(app, "snap_owner", &password).await?;
    fresh.get(&path).await?.expect_status(403);

    assert_eq!(before.resource::<Notice>(Notice::NAME)?.count().await?, 1);
    before.commit().await?;
    let mut after = app.snapshot_for(key).await?;
    assert!(!after.actor().can(VIEW));
    assert_eq!(after.resource::<Notice>(Notice::NAME)?.count().await?, 0);
    after.commit().await?;
    auth.set_active(owner.id, false).await?;
    assert!(matches!(
        app.snapshot_for(key).await,
        Err(Error::LoginRequired)
    ));
    Ok(())
}
