//! Stored formulas are read-only in current models, resource requests and
//! historical programs. An overflow must leave the pre-upgrade table usable.
use nuages::prelude::*;
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

#[derive(Model)]
#[model(name = "shop.Cost", table = "shop_cost")]
struct Original {
    id: Key<Self>,
    price: i64,
    #[column(db_column = "counted_units")]
    units: i64,
}

macro_rules! cost {
    ($model:ident $(, $modifier:meta)?) => {
        #[derive(Model)]
        #[model(name = "shop.Cost", table = "shop_cost")]
        #[schema(fields(id, price, units, credit, total, extra, discount))]
        struct $model {
            id: Key<Self>,
            $(#[$modifier])?
            price: i64,
            #[column(db_column = "counted_units")]
            units: i64,
            credit: Option<i64>,
            #[column(generated = price * units)]
            total: i64,
            #[column(generated = units - 1)]
            extra: i64,
            #[column(generated = credit + 2)]
            discount: Option<i64>,
        }
    }
}
cost!(Cost);
cost!(Checked, column(min = 0));

impl Policy for Cost {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some() {
            Filter::all()
        } else {
            Filter::none()
        }
    }

    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
}

const LABEL: &str = "shop.Cost";
const SEED: &str = "shop.cost_seed";
fn history(app: App) -> App {
    app.data_migration(DataMigration::new(SEED, 1, &[LABEL], |db| {
        Box::pin(seed(db))
    }))
}

async fn seed(mut db: Historical<'_>) -> Result<()> {
    use HistoricalValue::Integer;
    assert!(db.field(LABEL, "total")?.generated);
    let id = db
        .insert(
            LABEL,
            &[("price", Integer(3)), ("counted_units", Integer(5))],
        )
        .await?;
    assert_eq!(db.get(LABEL, id).await?.integer("total")?, Some(15));
    assert!(
        db.update(LABEL, id, &[("total", Integer(7))])
            .await
            .is_err()
    );
    db.update(LABEL, id, &[("counted_units", Integer(6))])
        .await?;
    assert_eq!(db.get(LABEL, id).await?.integer("total")?, Some(18));
    Ok(())
}

#[tokio::test]
async fn stored_columns_survive_failed_upgrade_retry_and_later_rebuild() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let original = App::new("Cost")
        .accounts(Accounts::username())
        .model::<Original>()
        .project(dir.path())?;
    original.migrations().make()?;
    original.migration_command("apply").await?;
    let old = original.start().await?;
    let bad = old
        .scope(Original::create([
            Original::PRICE.set(i64::MAX),
            Original::UNITS.set(2),
        ]))
        .await?;
    old.close().await;

    let next = history(
        App::new("Cost")
            .accounts(Accounts::username())
            .model::<Cost>()
            .resource(Resource::<Cost>::new().api("/costs/")),
    )
    .project(dir.path())?;
    let schema = next.migrations().make()?.unwrap();
    assert!(!next.migrations().rollout_from(1usize)?.allows_old_http);
    let recorded = std::fs::read(&schema)?;
    assert!(next.migration_command("apply").await.is_err());
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(next.database_path().unwrap()),
    )
    .await?;
    let prior: (i64, i64, i64) = sqlx::query_as("SELECT id, price, counted_units FROM shop_cost")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(prior, (bad.id.get(), i64::MAX, 2));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM pragma_table_xinfo('shop_cost') WHERE hidden != 0"
        )
        .fetch_one(&mut db)
        .await?,
        0
    );
    sqlx::query("UPDATE shop_cost SET price=6")
        .execute(&mut db)
        .await?;
    db.close().await?;
    next.migration_command("apply").await?;
    assert_eq!(recorded, std::fs::read(&schema)?);
    next.migrations().make_data(SEED, 1)?;
    next.migration_command("apply").await?;
    let app = next.start().await?;
    let key = Key::<Cost>::new(bad.id.get())?;
    app.scope(async {
        let row = Cost::get(key).await?;
        assert_eq!((row.total, row.extra, row.discount), (12, 1, None));
        let updated =
            Cost::update(key, None, [Cost::UNITS.set(4), Cost::CREDIT.set(Some(2))]).await?;
        assert_eq!(
            (updated.total, updated.extra, updated.discount),
            (24, 3, Some(4))
        );
        assert_eq!(
            Cost::filter(|c| c.total.gt(20))
                .values(|c| c.total)
                .get(key)
                .await?,
            24
        );
        assert!(matches!(
            Cost::create([Cost::PRICE.set(1), Cost::UNITS.set(1), Cost::TOTAL.set(9)]).await,
            Err(Error::Invalid("total"))
        ));
        assert!(matches!(
            Cost::query().update_where(|c| c.total.set(2)).await,
            Err(Error::Invalid("total"))
        ));
        assert!(
            Cost::create([Cost::PRICE.set(0), Cost::UNITS.set(i64::MIN)])
                .await
                .is_err()
        );
        Ok(())
    })
    .await?;
    let mut client = app.test_user("reader").await?.login().await?;
    let item = client
        .post_json("/costs/", json!({"price":"4","units":"3"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(item["total"], "12");
    assert!(
        (400..500).contains(
            &client
                .post_json("/costs/", json!({"price":"1","units":"2","total":"8"}))
                .await?
                .status()
        )
    );
    assert!(
        (400..500).contains(
            &client
                .patch_json(&format!("/costs/{key}/"), json!({"total":"8"}))
                .await?
                .status()
        )
    );
    app.close().await;

    let checked = history(
        App::new("Cost")
            .accounts(Accounts::username())
            .model::<Checked>(),
    )
    .project(dir.path())?;
    checked
        .migrations()
        .make_with(&[Upgrade::minimum::<Checked>("price")])?;
    checked.migration_command("apply").await?;
    let app = checked.start().await?;
    let ordered = app
        .scope(Checked::order_by(|c| c.id.asc()).values(|c| c.total).all())
        .await?;
    assert_eq!(ordered, [24, 18, 12]);
    app.close().await;
    Ok(())
}

#[test]
fn generated_inputs_need_compatible_storage_and_nullability() -> Result<()> {
    #[derive(Model)]
    #[model(name = "shop.Nullable", table = "shop_nullable")]
    struct Nullable {
        id: Key<Self>,
        units: Option<i64>,
        #[column(generated = units + 1)]
        total: i64,
    }
    #[derive(Model)]
    #[model(name = "shop.Label", table = "shop_label")]
    struct Label {
        id: Key<Self>,
        units: String,
        #[column(generated = units + 1)]
        total: i64,
    }
    for app in [
        App::new("Null").model::<Nullable>(),
        App::new("Text").model::<Label>(),
    ] {
        let root = tempfile::tempdir()?;
        let result = app.project(root.path()).and_then(|p| p.migrations().make());
        assert!(matches!(result, Err(Error::Schema(_))));
    }
    Ok(())
}

#[tokio::test]
async fn non_key_formulas_preserve_composite_identities() -> Result<()> {
    #[derive(Model)]
    #[model(name = "shop.Tier", table = "shop_tier", primary_key(zone, units))]
    struct Tier {
        zone: i64,
        #[column(db_column = "tier_units")]
        units: i64,
        price: i64,
    }
    #[derive(Model)]
    #[model(name = "shop.Tier", table = "shop_tier", primary_key(zone, units))]
    struct Quote {
        zone: i64,
        #[column(db_column = "tier_units")]
        units: i64,
        price: i64,
        #[column(generated = units * price)]
        total: i64,
    }
    let root = tempfile::tempdir()?;
    let old = App::new("Quote").composite::<Tier>().project(root.path())?;
    old.migrations().make()?;
    old.migration_command("apply").await?;
    let app = old.start().await?;
    let row = app
        .scope(Tier::create([
            Tier::ZONE.set(1),
            Tier::UNITS.set(2),
            Tier::PRICE.set(20),
        ]))
        .await?;
    assert_eq!(row.price, 20);
    let key = row.pk();
    app.close().await;

    let current = App::new("Quote")
        .composite::<Quote>()
        .project(root.path())?;
    current.migrations().make()?;
    current.migration_command("apply").await?;
    let app = current.start().await?;
    app.scope(async {
        let row = Quote::get(key).await?;
        assert_eq!((row.pk(), row.total), (key, 40));
        let row = Quote::update(key, [Quote::PRICE.set(30)]).await?;
        assert_eq!((row.price, row.total), (30, 60));
        assert!(matches!(
            Quote::update(key, [Quote::TOTAL.set(10)]).await,
            Err(Error::Invalid("total"))
        ));
        assert!(matches!(
            Quote::create([
                Quote::ZONE.set(1),
                Quote::UNITS.set(3),
                Quote::PRICE.set(4),
                Quote::TOTAL.set(12)
            ])
            .await,
            Err(Error::Invalid("total"))
        ));
        assert_eq!(Quote::count().await?, 1);
        Ok(())
    })
    .await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn existing_reads_require_an_explicit_generated_mapping() -> Result<()> {
    #[derive(Model)]
    #[model(name = "shop.Cost", table = "shop_cost")]
    struct ComputedPrice {
        id: Key<Self>,
        #[column(generated = units * 3)]
        price: i64,
        #[column(db_column = "counted_units")]
        units: i64,
    }

    for (generated, ddl) in [
        (
            false,
            "CREATE TABLE shop_cost(id INTEGER PRIMARY KEY, counted_units INTEGER NOT NULL, price INTEGER NOT NULL DEFAULT 6)",
        ),
        (
            true,
            "CREATE TABLE shop_cost(id INTEGER PRIMARY KEY, counted_units INTEGER NOT NULL, price INTEGER GENERATED ALWAYS AS (counted_units * 3) STORED NOT NULL)",
        ),
    ] {
        let root = tempfile::tempdir()?;
        let project = App::new("External").project(root.path())?;
        let path = project.database_path().unwrap();
        std::fs::create_dir_all(path.parent().unwrap())?;
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true);
        let mut db = SqliteConnection::connect_with(&opts).await?;
        sqlx::query(ddl).execute(&mut db).await?;
        sqlx::query("INSERT INTO shop_cost(counted_units) VALUES(2)")
            .execute(&mut db)
            .await?;
        db.close().await?;
        let ordinary = project.existing().model::<Original>();
        let explicit = project.existing().model::<ComputedPrice>();
        assert_eq!(ordinary.compare().await?.is_compatible(), !generated);
        let report = explicit.compare().await?;
        assert_eq!(report.is_compatible(), generated, "{report:?}");
        if generated {
            assert!(
                report
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("generated expression not compared"))
            );
            let row = explicit
                .read(async |tx| tx.one(&ComputedPrice::query()).await)
                .await?;
            assert_eq!(row.price, 6);
        } else {
            assert!(matches!(
                explicit.read(async |_| Ok(())).await,
                Err(Error::Schema(_))
            ));
        }
    }
    Ok(())
}
