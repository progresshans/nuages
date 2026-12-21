//! Public storage budgets across authentication, query scope and row delivery.
use nuages::prelude::*;
use serde_json::json;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Model)]
#[model(name = "deadlines.Team", table = "deadline_team")]
struct Team {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    owner: Ref<User>,
}

#[derive(Model)]
#[model(name = "deadlines.Item", table = "deadline_item", scope = team)]
struct Item {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    team: Ref<Team>,
    number: i64,
}

fn items() -> Query<Item> {
    Query::new(Filter::all()).order_by(Item::NUMBER.desc())
}

pub(super) fn register(app: App) -> App {
    let report = Route::get(
        "deadline.report",
        "/deadline/{team}/",
        || json!({"type":"object"}),
        |ctx| async move {
            let mode = ctx.query::<&str>("mode")?;
            let limit = if mode == Some("expired") {
                Deadline::after(Duration::ZERO)?
            } else {
                Deadline::cancellable()
            };
            let mut command = ctx.command_with(&limit).await?;
            assert!(command.is_read_only());
            let team = ctx.path_key::<Team>("team")?;
            let group = command
                .get(&Query::<Team>::new(Filter::all()), team)
                .await?;
            if command.actor().key_for::<User>() != Some(group.owner.id()) {
                return Err(Error::Forbidden);
            }
            command.scope(team)?;
            let mut sum = 0;
            let count = command
                .stream(&items(), |row: Item| {
                    let cancel = mode == Some("cancel");
                    if cancel {
                        limit.cancel();
                    }
                    sum += row.number;
                    async move {
                        if cancel {
                            std::future::pending::<()>().await;
                        }
                        Ok(())
                    }
                })
                .await?;
            command.commit().await?;
            ctx.json(json!({"count":count,"sum":sum}))
        },
    )
    .query("mode");
    app.commands().model::<Team>().model::<Item>().route(report)
}

pub(super) async fn exercise(app: &Application, _root: &Path) -> Result<()> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app
        .auth()?
        .create_user("deadline_reader", &password)
        .await?;
    let owner = actor.key_for::<User>().unwrap();
    let mut tx = app.transaction().await?;
    let local = tx.insert(vec![Team::OWNER.set(Ref::new(owner))]).await?.id;
    let other = tx.insert(vec![Team::OWNER.set(Ref::new(owner))]).await?.id;
    tx.scope(other)?;
    tx.insert(vec![Item::NUMBER.set(99)]).await?;
    tx.commit().await?;

    let mut tx = app.transaction_with(&Deadline::cancellable()).await?;
    assert!(matches!(
        tx.stream(&items(), async |_| Ok(())).await,
        Err(Error::Forbidden)
    ));
    tx.scope(local)?;
    tx.insert_many((1..=3).map(|n| vec![Item::NUMBER.set(n)]).collect())
        .await?;
    let mut numbers = vec![];
    let count = tx
        .stream(&items(), |item| {
            numbers.push(item.number);
            std::future::ready(Ok(()))
        })
        .await?;
    assert_eq!((count, numbers), (3, vec![3, 2, 1]));
    tx.commit().await?;

    let mut client = app.client();
    let path = format!("/deadline/{local}/");
    client.get(&path).await?.expect_status(401);
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"deadline_reader","password":password}),
        )
        .await?
        .expect_status(200);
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
    let report = client.get(&path).await?.expect_status(200).json()?;
    assert_eq!(report, json!({"count":3, "sum":6}));

    // A cancellation observed before COMMIT is a known refusal. Neither the
    // staged audit nor the success hook may survive it.
    let budget = Deadline::cancellable();
    let mut command = app.command_with(owner, &budget).await?;
    command.scope(local)?;
    let id = command.insert(vec![Item::NUMBER.set(4)]).await?.id;
    command.record(id, "stopped", &["number"], 1, true).await?;
    let called = Arc::new(AtomicBool::new(false));
    let flag = called.clone();
    command.after_commit(move || flag.store(true, Ordering::SeqCst))?;
    budget.cancel();
    assert!(matches!(command.commit().await, Err(Error::Cancelled)));
    assert!(!called.load(Ordering::SeqCst));
    assert!(app.audit(Item::NAME, id.get()).await?.is_empty());
    let mut tx = app.transaction().await?;
    tx.scope(local)?;
    assert_eq!(tx.count(&items()).await?, 3);
    tx.rollback().await
}
