//! The same history must keep the inline constraint, the order of both
//! renamed index members, an explicit scoped FK index and an implicit UUID FK.
use crate::data::migration::{Table, composite};
use crate::{
    App, Error, Result,
    data::{Key, Model, Ref, Upgrade, UuidKey, UuidRef, migration::Migrations},
    db::{self, Pool},
};
use std::{fs, path::Path};

#[derive(Model)]
#[model(name = "market.Shop", table = "rename_shop")]
struct Shop {
    id: Key<Self>,
    label: String,
}

#[derive(Model)]
#[model(name="market.Rack", table="rename_rack", scope=shop)]
struct Rack {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    shop: Ref<Shop>,
}

#[derive(Model)]
#[model(name="market.Batch",table="rename_batch",scope=shop)]
struct Batch {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    shop: Ref<Shop>,
}

macro_rules! item {
    ($item:ident, $code:ident, $label:ident, $location:ident, $batch:ident) => {
        #[derive(Model)]
        #[model(name="market.Item", table="rename_item", scope=owner,
                            unique(owner,$label), index($label,$code), index(owner,$location))]
        struct $item {
            id: Key<Self>,
            #[column(on_delete=Restrict)]
            owner: Ref<Shop>,
            #[column(unique, max_len = 16)]
            $code: String,
            #[column(max_len = 40)]
            $label: String,
            #[column(on_delete=Restrict)]
            $location: Ref<Rack>,
            #[column(on_delete=Restrict)]
            $batch: Option<UuidRef<Batch>>,
        }
    };
}

item!(Original, code, label, location, batch);
item!(Item, sku, title, rack, shipment);

fn edits() -> [Upgrade; 4] {
    [
        ("code", "sku"),
        ("label", "title"),
        ("location", "rack"),
        ("batch", "shipment"),
    ]
    .map(|(from, to)| Upgrade::rename::<Item>(from, to))
}

fn tables<M: Model>(base: Migrations) -> Migrations {
    base.model::<Shop>()
        .model::<Rack>()
        .model::<Batch>()
        .model::<M>()
}

fn app_with<M: Model>(app: App) -> App {
    app.model::<Shop>()
        .model::<Rack>()
        .model::<Batch>()
        .model::<M>()
}

pub(in crate::data::migration) fn register(app: App) -> App {
    app_with::<Item>(app)
}

// Keep the two historical Show migrations intact. The next file installs
// the old market schema and the fourth applies the four constrained edits.
pub(super) fn fresh(files: &Path, replay: bool) -> Result<Migrations> {
    let base = || Migrations::new(files).model::<super::Show>();
    let current = tables::<Item>(base());
    if replay {
        tables::<Original>(base()).make()?.unwrap();
        current.make_with(&edits())?.unwrap();
    } else {
        current.make()?.unwrap();
    }
    Ok(current)
}

#[test]
fn a_rename_cannot_reorder_keys_or_silently_retarget_a_relation() -> Result<()> {
    use crate::data::migration::upgrade;
    let root = tempfile::tempdir()?;
    let base = || Migrations::new(root.path());
    tables::<Original>(base()).make()?;
    let review = tables::<Item>(base()).review_draft()?;
    assert!(review.blocker.is_some() && review.automatic.is_empty());
    assert_eq!(
        review.decisions,
        [
            ("code", "sku"),
            ("label", "title"),
            ("location", "rack"),
            ("batch", "shipment"),
        ]
        .map(|(from, to)| crate::data::MigrationDecision::RenameColumn {
            model: Item::NAME.into(),
            from: from.into(),
            to: to.into(),
        })
    );
    let old = tables::<Original>(base()).schema()?;
    let mut new = tables::<Item>(base()).schema()?;
    let ops = upgrade::requested(&old, &mut new, &edits())?;
    assert!(upgrade::replay(&old, &new, &ops)?);
    // Physical spellings are valid too. Replay depends only on those names.
    let mut physical = edits();
    physical[2] = Upgrade::rename::<Item>("location_id", "rack_id");
    let again = upgrade::requested(&old, &mut new, &physical)?;
    assert!(again == ops);
    for (name, change) in [
        ("key order", 0),
        ("target", 1),
        ("uniqueness", 2),
        ("composite unique", 3),
    ] {
        let mut changed = new.clone();
        let item = changed.models.get_mut(Item::NAME).unwrap();
        match change {
            0 => item.indexes[0].reverse(),
            1 => {
                item.columns
                    .iter_mut()
                    .find(|c| c.name == "rack_id")
                    .unwrap()
                    .target = Some("rename_shop".into())
            }
            2 => {
                item.columns
                    .iter_mut()
                    .find(|c| c.name == "sku")
                    .unwrap()
                    .unique = false
            }
            _ => item.unique.retain(|key| !key.iter().any(|k| k == "title")),
        }
        assert!(
            !matches!(upgrade::replay(&old, &changed, &ops), Ok(true)),
            "{name}"
        );
    }
    Ok(())
}

const BATCH: &str = "035c7f56-9619-49a1-95b0-4fc776fefbe3";

async fn seed(pool: &Pool) -> Result<()> {
    db::query("INSERT INTO rename_shop(label) VALUES ('west'), ('east')")
        .execute(pool)
        .await?;
    db::query("INSERT INTO rename_rack(shop_id) VALUES (1), (2)")
        .execute(pool)
        .await?;
    db::query("INSERT INTO rename_batch(id,shop_id) VALUES (?,1)")
        .bind(BATCH)
        .execute(pool)
        .await?;
    Ok(())
}

pub(super) async fn fresh_data(pool: &Pool) -> Result<()> {
    seed(pool).await?;
    db::query(
        "INSERT INTO rename_item(owner_id,sku,title,rack_id,shipment_id)
               VALUES (1,'A-1','기존',1,?)",
    )
    .bind(BATCH)
    .execute(pool)
    .await?;
    verify(pool, 1).await
}

async fn verify(pool: &Pool, highest: i64) -> Result<()> {
    let row: (i64, String, String, i64, String) =
        db::query_as("SELECT id,sku,title,rack_id,shipment_id FROM rename_item WHERE owner_id=1")
            .fetch_one(pool)
            .await?;
    assert_eq!(row, (1, "A-1".into(), "기존".into(), 1, BATCH.into()));
    let table = Table::from_model::<Item>()?;
    for key in [["owner_id", "rack_id"], ["title", "sku"]] {
        composite::verify_index(pool, &table, &key).await?;
    }
    if pool.dialect() == db::Dialect::MySql {
        crate::data::migration::key_tests::verify_index(pool, "rename_item", "shipment_id", true)
            .await?;
    }
    for sql in [
        "UPDATE rename_item SET rack_id=2",
        "UPDATE rename_item SET shipment_id='1d7f843c-e510-4829-bd99-c841ec6df935'",
        "DELETE FROM rename_rack WHERE id=1",
        "DELETE FROM rename_batch",
    ] {
        assert!(
            matches!(
                db::query(sql).execute(pool).await.map_err(Error::from),
                Err(Error::Constraint)
            ),
            "{sql}"
        );
    }
    // Rejected inserts can still advance PostgreSQL and MySQL sequences.
    // Check the first successful allocation before probing uniqueness.
    db::query("INSERT INTO rename_item(owner_id,sku,title,rack_id) VALUES (2,'A-2','기존',2)")
        .execute(pool)
        .await?;
    let next: i64 = db::query_scalar("SELECT id FROM rename_item WHERE owner_id=2")
        .fetch_one(pool)
        .await?;
    assert!(next > highest);
    for sql in [
        "INSERT INTO rename_item(owner_id,sku,title,rack_id) VALUES (2,'A-1','other',2)",
        "INSERT INTO rename_item(owner_id,sku,title,rack_id) VALUES (1,'A-3','기존',1)",
    ] {
        assert!(
            matches!(
                db::query(sql).execute(pool).await.map_err(Error::from),
                Err(Error::Duplicate)
            ),
            "{sql}"
        );
    }
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
) -> Result<()> {
    let old = app_with::<Original>(base()).project(root)?;
    let first = old.migrations().make()?.unwrap();
    let original = fs::read(&first)?;
    old.migration_command("apply").await?;
    seed(pool).await?;
    db::query(
        "INSERT INTO rename_item(owner_id,code,label,location_id,batch_id)
               VALUES (1,'A-1','기존',1,?), (2,'Z','retired',2,NULL)",
    )
    .bind(BATCH)
    .execute(pool)
    .await?;
    db::query("DELETE FROM rename_item WHERE code='Z'")
        .execute(pool)
        .await?;
    let current = register(base()).project(root)?;
    let migrations = current.migrations();
    assert!(migrations.preview().is_err());
    assert!(migrations.preview_with(&edits()[1..]).is_err());
    assert!(migrations.preview_with(&edits())?.is_some());
    let second = migrations.make_with(&edits())?.unwrap();
    let edits_bytes = fs::read(&second)?;
    current.migration_command("plan").await?;
    if pool.dialect() == db::Dialect::Sqlite {
        db::query("CREATE VIEW old_stock AS SELECT code,location_id FROM rename_item")
            .execute(pool)
            .await?;
        assert!(current.migration_command("apply").await.is_err());
        let kept: String = db::query_scalar("SELECT code FROM old_stock WHERE location_id=1")
            .fetch_one(pool)
            .await?;
        assert_eq!(kept, "A-1");
        db::query("DROP VIEW old_stock").execute(pool).await?;
    } else {
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        crate::data::migration::server::tests::interrupt_rename(pool, migrations).await?;
    }
    current.migration_command("apply").await?;
    pool.migrate(migrations, "check").await?;
    assert!(migrations.preview()?.is_none());
    assert_eq!(fs::read(first)?, original);
    assert_eq!(fs::read(second)?, edits_bytes);
    verify(pool, 2).await
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn constrained_renames_keep_data_and_retry_a_failed_rebuild() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("Market"), dir.path()).await?;
    pool.close().await;
    Ok(())
}
