//! Direct storage identities, independent of the engine's default handling
//! of duplicate rows and transaction-aborting statement failures.
use nuages::prelude::*;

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
        .model::<Label>()
        .model::<Audited>()
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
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
    concurrent(app).await
}

async fn concurrent(app: &Application) -> Result<()> {
    let key = || [Depot::CODE.set("contested".into())];
    let mut winner = app.transaction().await?;
    let (row, created) = winner.get_or_create(key(), [Depot::UNITS.set(20)]).await?;
    assert!(created);
    // Leave a creator uncommitted while another connection tries the same
    // identity. SQLite waits at BEGIN IMMEDIATE, servers at the UNIQUE check.
    let other = async {
        let mut tx = app.transaction().await?;
        let result = tx.get_or_create(key(), [Depot::UNITS.set(30)]).await?;
        tx.commit().await?;
        Ok::<_, Error>(result)
    };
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
