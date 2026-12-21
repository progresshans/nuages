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

const VIEW: &str = "snap.view";
const GROUP: &str = "snap.staff";
const PATH: &str = "/snapshots/{room}/";

fn arrivals() -> Query<Visit> {
    Query::new(Visit::PRESENT.eq(true))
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
            let mut cmd = ctx.snapshot().await?;
            let room = authorize(&ctx, &mut cmd).await?;
            assert!(cmd.is_read_only());
            assert!(matches!(
                cmd.lock(&Query::<Room>::new(Filter::all()), room.id).await,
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
            cmd.commit().await?;
            ctx.json(true)
        },
    );
    (
        app.commands()
            .model::<Room>()
            .model::<Visit>()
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
    let room = cmd.get(&Query::<Room>::new(Filter::all()), id).await?;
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
    let rooms = Query::<Room>::new(Filter::all());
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

    gate.during(
        &mut client,
        &format!("{path}?mode=revoke"),
        auth.set_permission(GROUP, VIEW, false),
    )
    .await?
    .expect_status(401);
    let mut fresh = login(app, "snap_owner", &password).await?;
    fresh.get(&path).await?.expect_status(403);
    Ok(())
}
