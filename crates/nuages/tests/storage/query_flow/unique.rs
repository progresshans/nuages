//! Direct storage identities, independent of the engine's default handling
//! of duplicate rows and transaction-aborting statement failures.
use nuages::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

mod imports;

#[derive(Model)]
#[model(name = "stock.Depot", table = "stock_depot")]
struct Depot {
    id: UuidKey<Self>,
    #[column(unique, max_len = 64)]
    code: String,
    #[column(unique, max_len = 64)]
    alternate: Option<String>,
    #[column(default = 12)]
    units: i64,
}

#[derive(Model)]
#[model(name = "stock.Bin", table = "stock_bin", scope = depot, unique(depot, aisle, slot))]
struct Bin {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    depot: UuidRef<Depot>,
    aisle: i64,
    slot: i64,
    units: i64,
}

#[derive(Model)]
#[model(name = "stock.Label", table = "stock_label")]
struct Label {
    id: Key<Self>,
    #[column(unique)]
    code: i64,
    active: bool,
    version: Revision,
}

#[derive(Model)]
#[model(name = "stock.Audited", table = "stock_audited", audit = Required)]
struct Audited {
    id: Key<Self>,
    #[column(unique)]
    code: i64,
}

pub(super) fn register(app: App) -> App {
    app.model::<Depot>()
        .model::<Bin>()
        .model::<imports::Stock>()
        .model::<Label>()
        .model::<Audited>()
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    app.scope(atomic(async {
        assert!(matches!(
            Audited::for_update().get([]).await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            Audited::query().update_where(|r| r.code.set(5)).await,
            Err(Error::Forbidden)
        ));
        Ok(())
    }))
    .await?;
    let d = Depot::cols();
    let mut tx = app.transaction().await?;
    let code = || [d.code.set("A".into())];
    let alt = || d.alternate.set(Some("north".into()));
    let (first, created) = tx.get_or_create(code(), [alt()]).await?;
    assert!(created);
    assert_eq!(first.units, 12);
    let (again, created) = tx.get_or_create(code(), [d.units.set(2)]).await?;
    assert!(!created);
    assert_eq!((again.id, again.units), (first.id, 12));
    let (updated, created) = tx.update_or_create(code(), [d.units.set(3)]).await?;
    assert!(!created);
    assert_eq!((updated.id, updated.units), (first.id, 3));
    assert_eq!(updated.alternate.as_deref(), Some("north"));
    let (second, created) = tx
        .update_or_create([d.code.set("B".into())], [d.units.set(0)])
        .await?;
    assert!(created);

    // An unrelated unique key is not an existing-row result. Even on
    // PostgreSQL the statement rollback leaves previous work committable.
    assert!(matches!(
        tx.get_or_create([d.code.set("C".into())], [alt()]).await,
        Err(Error::Duplicate)
    ));
    assert!(matches!(
        tx.update_or_create([d.code.set("B".into())], [alt()]).await,
        Err(Error::Duplicate)
    ));
    assert_eq!(tx.count(&Depot::query()).await?, 2);
    assert!(matches!(
        tx.get_or_create([d.alternate.set(None)], code()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.get_or_create([d.units.set(3)], code()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.get_or_create(code(), code()).await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.get_or_create(code(), [d.units.set_expr(d.units.expr())])
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        tx.get_or_create([Audited::CODE.set(1)], []).await,
        Err(Error::Forbidden)
    ));

    let label = || [Label::CODE.set(1)];
    let (saved, _) = tx.get_or_create(label(), [Label::ACTIVE.set(true)]).await?;
    assert_eq!(saved.version.get(), 1);
    assert!(matches!(
        tx.update_or_create(label(), [Label::ACTIVE.set(false)])
            .await,
        Err(Error::Invalid(_))
    ));
    let bin = || [Bin::SLOT.set(3), Bin::AISLE.set(7)];
    assert!(matches!(
        tx.get_or_create(bin(), [Bin::UNITS.set(1)]).await,
        Err(Error::Forbidden)
    ));
    tx.commit().await?;

    for depot in [first.id, second.id] {
        let mut tx = app.transaction().await?;
        tx.scope(depot)?;
        let (saved, created) = tx.get_or_create(bin(), [Bin::UNITS.set(4)]).await?;
        assert!(created);
        assert_eq!(saved.depot.id(), depot);
        assert!(matches!(
            tx.get_or_create(bin(), [Bin::DEPOT.set(UuidRef::new(first.id))])
                .await,
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            tx.get_or_create([Bin::SLOT.set(3)], [Bin::UNITS.set(4)])
                .await,
            Err(Error::Invalid(_))
        ));
        tx.commit().await?;
    }
    let mut read = app.snapshot().await?;
    assert!(matches!(
        read.get_or_create(code(), []).await,
        Err(Error::Forbidden)
    ));
    read.rollback().await?;
    model_writes(app).await?;
    scoped_writes(app, first.id, second.id).await?;
    batch(app, first.id).await?;
    imports::exercise(app, first.id, second.id).await?;
    concurrent(app).await
}

async fn model_writes(app: &Application) -> Result<()> {
    let d = Depot::cols();
    let key = || [d.code.set("model".into())];
    let occupied = || [d.alternate.set(Some("north".into()))];
    assert!(matches!(
        Depot::get_or_create(key(), []).await,
        Err(Error::Schema(_))
    ));
    let (first, inserted) = app.scope(Depot::get_or_create(key(), [])).await?;
    assert!(inserted);
    assert_eq!(first.units, 12);
    let (same, inserted) = app
        .scope(Depot::get_or_create(key(), [d.units.set(20)]))
        .await?;
    assert!(!inserted);
    assert_eq!((same.id, same.units), (first.id, 12));

    // A standalone conflict rolls back. A later conflict inside an atomic
    // block also undoes earlier successful calls on that connection.
    let failed = app.scope(Depot::update_or_create(key(), occupied())).await;
    assert!(matches!(failed, Err(Error::Duplicate)));
    let failed = app
        .scope(atomic(async {
            let (changed, inserted) = Depot::update_or_create(key(), [d.units.set(44)]).await?;
            assert!(!inserted);
            assert_eq!((changed.id, changed.units), (first.id, 44));
            Depot::get_or_create([d.code.set("collision".into())], occupied()).await?;
            Ok(())
        }))
        .await;
    assert!(matches!(failed, Err(Error::Duplicate)));
    let stored = app.scope(Depot::get(first.id)).await?;
    assert_eq!((stored.units, stored.alternate), (12, None));

    let read = app.snapshot().await?;
    assert!(matches!(
        read.run(Depot::get_or_create(key(), [])).await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        app.scope(Audited::get_or_create([Audited::CODE.set(2)], []))
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        app.scope(Label::update_or_create(
            [Label::CODE.set(1)],
            [Label::ACTIVE.set(false)]
        ))
        .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        app.scope(Bin::get_or_create(
            [Bin::AISLE.set(7), Bin::SLOT.set(3)],
            [Bin::UNITS.set(1)]
        ))
        .await,
        Err(Error::Forbidden)
    ));
    Ok(())
}

async fn scoped_writes(
    app: &Application,
    depot: UuidKey<Depot>,
    other: UuidKey<Depot>,
) -> Result<()> {
    let key = || [Bin::AISLE.set(7), Bin::SLOT.set(3)];
    let commits = Arc::new(AtomicUsize::new(0));
    let track = |tx: &mut Transaction| {
        let committed = commits.clone();
        tx.after_commit(move || {
            committed.fetch_add(1, Ordering::SeqCst);
        })
    };
    let mut tx = app.transaction().await?;
    tx.scope(depot)?;
    track(&mut tx)?;
    let failed = tx
        .run(async {
            let (updated, inserted) = Bin::update_or_create(key(), [Bin::UNITS.set(11)]).await?;
            assert!(!inserted);
            assert_eq!((updated.depot.id(), updated.units), (depot, 11));
            Bin::get_or_create(key(), [Bin::DEPOT.set(UuidRef::new(other))]).await?;
            Ok(())
        })
        .await;
    assert!(matches!(failed, Err(Error::Forbidden)));
    assert_eq!(commits.load(Ordering::SeqCst), 0);

    let mut tx = app.transaction().await?;
    tx.scope(depot)?;
    track(&mut tx)?;
    tx.run(async {
        let (stored, inserted) = Bin::get_or_create(key(), [Bin::UNITS.set(1)]).await?;
        assert!(!inserted);
        assert_eq!((stored.depot.id(), stored.units), (depot, 4));
        let (new, inserted) =
            Bin::update_or_create([Bin::SLOT.set(5), Bin::AISLE.set(7)], [Bin::UNITS.set(8)])
                .await?;
        assert!(inserted);
        assert_eq!((new.depot.id(), new.units), (depot, 8));
        assert_eq!(commits.load(Ordering::SeqCst), 0);
        Ok(())
    })
    .await?;
    assert_eq!(commits.load(Ordering::SeqCst), 1);

    // The explicit retry runner must preserve a different unique constraint
    // violation. It neither replays the callback nor fires its commit hook.
    let mut attempts = 0;
    let result = app
        .retry_transaction(TransactionRetry::max_retries(2), async |tx| {
            attempts += 1;
            track(tx)?;
            tx.get_or_create(
                [Depot::CODE.set("collision".into())],
                [Depot::ALTERNATE.set(Some("north".into()))],
            )
            .await
        })
        .await;
    assert!(matches!(result, Err(Error::Duplicate)));
    assert_eq!((attempts, commits.load(Ordering::SeqCst)), (1, 1));
    Ok(())
}

async fn concurrent(app: &Application) -> Result<()> {
    let key = || [Depot::CODE.set("contested".into())];
    let mut winner = app.transaction().await?;
    let (row, created) = winner.get_or_create(key(), [Depot::UNITS.set(20)]).await?;
    assert!(created);
    // Leave a creator uncommitted while another connection tries the same
    // identity. SQLite waits at BEGIN IMMEDIATE, servers at the UNIQUE check.
    let other = app.scope(Depot::get_or_create(key(), [Depot::UNITS.set(30)]));
    let mut other = std::pin::pin!(other);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(40), &mut other)
            .await
            .is_err()
    );
    winner.commit().await?;
    let (same, created) = other.await?;
    assert!(!created);
    assert_eq!((same.id, same.units), (row.id, 20));
    Ok(())
}

async fn batch(app: &Application, depot: UuidKey<Depot>) -> Result<()> {
    let mut tx = app.transaction().await?;
    let d = Depot::cols();
    let row = |code: &str, units| vec![d.code.set(code.into()), d.units.set(units)];
    // A supplied value equal to the existing one still counts as matched.
    assert_eq!(
        tx.insert_many_on_conflict(vec![row("A", 40), row("C", 50)], d.code, OnConflict::Ignore)
            .await?,
        1
    );
    let before = tx.one(&Depot::filter(|d| d.code.eq("A"))).await?;
    assert_eq!((before.id, before.units), (depot, 3));
    assert_eq!(
        tx.insert_many_on_conflict(
            vec![
                row("A", 40),
                row("C", 50),
                vec![d.code.set("D".into()), d.alternate.set(Some("west".into()))]
            ],
            d.code,
            OnConflict::Update
        )
        .await?,
        3
    );
    let after = tx.get(&Depot::query(), depot).await?;
    assert_eq!(after.units, 40);
    assert_eq!(after.alternate.as_deref(), Some("north"));
    assert_eq!(tx.one(&Depot::filter(|d| d.code.eq("D"))).await?.units, 12);

    // The first shape starts a separate SQL group. A later collision on
    // another key must undo the insertion and any earlier update.
    for mode in [OnConflict::Update, OnConflict::Ignore] {
        assert!(matches!(
            tx.insert_many_on_conflict(
                vec![
                    row("A", 61),
                    row("E", 60),
                    vec![
                        d.code.set("F".into()),
                        d.alternate.set(Some("north".into()))
                    ]
                ],
                d.code,
                mode
            )
            .await,
            Err(Error::Duplicate)
        ));
        let missing = Depot::filter(|d| d.code.is_in(["E".into(), "F".into()]));
        assert!(!tx.exists(&missing).await?);
        let original = tx.get(&Depot::query(), depot).await?;
        assert_eq!((original.code.as_str(), original.units), ("A", 40));
        assert_eq!(original.alternate.as_deref(), Some("north"));
    }
    for invalid in [vec![row("X", 1), row("X", 2)], vec![vec![d.units.set(0)]]] {
        assert!(matches!(
            tx.insert_many_on_conflict(invalid, d.code, OnConflict::Ignore)
                .await,
            Err(Error::Invalid(_))
        ));
    }
    assert!(matches!(
        tx.insert_many_on_conflict(
            vec![vec![Label::CODE.set(1), Label::ACTIVE.set(false)]],
            Label::CODE,
            OnConflict::Update
        )
        .await,
        Err(Error::Invalid(_))
    ));
    let key = (Bin::SLOT, Bin::AISLE);
    assert!(matches!(
        tx.insert_many_on_conflict(Vec::new(), key, OnConflict::Ignore)
            .await,
        Err(Error::Forbidden)
    ));
    tx.scope(depot)?;
    let bin = |slot| vec![Bin::AISLE.set(7), Bin::SLOT.set(slot), Bin::UNITS.set(9)];
    assert_eq!(
        tx.insert_many_on_conflict(vec![bin(3), bin(4)], key, OnConflict::Update)
            .await?,
        2
    );
    assert_eq!(tx.count(&Bin::filter(|b| b.units.eq(9))).await?, 2);
    tx.commit().await
}
