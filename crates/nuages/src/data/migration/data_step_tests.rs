//! Exercise the public maintenance API on a real database. The active Rust
//! model no longer has "code" when this history is replayed after the rename.
use super::{
    DataMigration, Historical, HistoricalValue as Value, MigrationChange, Migrations, Upgrade,
};
use crate::{
    Error, Result,
    data::{Key, Model, ObjectId, Revision, UuidKey, UuidRef},
    db::{self, Pool},
};
use std::path::Path;

mod conversions;

const ITEM: &str = "billing.Item";
const LINE: &str = "billing.Line";
const OP: &str = "billing.link";

#[derive(Model)]
#[model(name = "billing.Item", table = "p21_item")]
struct Item {
    id: UuidKey<Self>,
    #[column(max_len = 40, unique)]
    name: String,
    price: i64,
    #[column(default = true)]
    active: bool,
}

macro_rules! line {
    ($model:ident, $code:ident) => {
        #[derive(Model)]
        #[model(name = "billing.Line", table = "p21_line")]
        struct $model {
            id: Key<Self>,
            $code: String,
            rate: i64,
            quantity: i64,
            #[column(on_delete=Restrict)]
            item: Option<UuidRef<Item>>,
            total: Option<i64>,
            version: Revision,
        }
    };
}
line!(Line, code);
line!(Current, sku);

async fn link(mut db: Historical<'_>) -> Result<()> {
    assert_eq!(db.table(ITEM)?, "p21_item");
    assert_eq!(db.related_model(LINE, "item_id")?, ITEM);
    assert_eq!(db.field(ITEM, "active")?.default, Some(Value::Bool(true)));
    assert!(db.field(ITEM, "name")?.unique);
    assert!(db.field(LINE, "code").is_ok());
    assert!(db.field(LINE, "sku").is_err());
    assert!(matches!(
        db.page("accounts", None, 1).await,
        Err(Error::Forbidden)
    ));
    assert!(db.page(LINE, None, 0).await.is_err());
    let mut cursor = None;
    loop {
        let rows = db.page(LINE, cursor, 1).await?;
        let Some(row) = rows.first() else {
            break;
        };
        cursor = Some(row.id());
        let name = Value::Text(row.text("code")?.ok_or(Error::Storage)?.to_owned());
        let rate = row.integer("rate")?.ok_or(Error::Storage)?;
        let id = match db.find(ITEM, "name", name.clone()).await? {
            Some(product) if product.integer("price")? == Some(rate) => product.id(),
            Some(_) => return Err(Error::Invalid("conflicting historical rate")),
            None => {
                db.insert(ITEM, &[("name", name), ("price", Value::Integer(rate))])
                    .await?
            }
        };
        assert!(matches!(id, ObjectId::Uuid(_)));
        assert_eq!(db.get(ITEM, id).await?.get("active")?, &Value::Bool(true));
        assert!(
            db.update(LINE, row.id(), &[("version", Value::Integer(4))])
                .await
                .is_err()
        );
        assert!(
            db.update(LINE, row.id(), &[("item_id", Value::Key(row.id()))])
                .await
                .is_err()
        );
        db.update(LINE, row.id(), &[("item_id", Value::Key(id))])
            .await?;
    }
    Ok(())
}

async fn total(mut db: Historical<'_>, undo: bool) -> Result<()> {
    let mut cursor = None;
    loop {
        let lines = db.page(LINE, cursor, 2).await?;
        if lines.is_empty() {
            break;
        }
        for line in lines {
            cursor = Some(line.id());
            let item = db
                .get(ITEM, line.reference("item_id")?.ok_or(Error::Storage)?)
                .await?;
            let price = item.integer("price")?.ok_or(Error::Storage)?;
            let quantity = line.integer("quantity")?.ok_or(Error::Storage)?;
            let amount = price.checked_mul(quantity).ok_or(Error::Constraint)?;
            if line.integer("total")? != undo.then_some(amount) {
                return Err(Error::Invalid("the total changed since conversion"));
            }
            let value = if undo {
                Value::Null
            } else {
                Value::Integer(amount)
            };
            db.update(LINE, line.id(), &[("total", value)]).await?;
        }
    }
    Ok(())
}

fn programs(m: Migrations) -> Migrations {
    m.data_migration(
        DataMigration::new(OP, 1, &[LINE, ITEM], |db| Box::pin(link(db)))
            .source("original handler"),
    )
    .data_migration(
        DataMigration::new(OP, 2, &[LINE, ITEM], |db| Box::pin(total(db, false)))
            .reverse(|db| Box::pin(total(db, true))),
    )
}

fn schema<M: Model>(root: &Path) -> Migrations {
    Migrations::new(root).model::<Item>().model::<M>()
}

#[test]
fn cross_app_dependencies_use_the_full_version_and_the_verified_prefix() -> Result<()> {
    let root = tempfile::tempdir()?;
    let raw = schema::<Line>(root.path());
    let a = DataMigration::new("catalog.load", 2, &[ITEM], |_| Box::pin(async { Ok(()) }));
    let b = DataMigration::new("billing.link", 3, &[LINE, ITEM], |_| {
        Box::pin(async { Ok(()) })
    });
    let pipeline = raw
        .clone()
        .data_migration(b.clone().requires("catalog.load", 2))
        .data_migration(a.clone());
    let first = pipeline.make()?.unwrap();
    let original = std::fs::read(&first)?;
    for bad in [
        raw.clone()
            .data_migration(b.clone().requires("catalog.load", 1))
            .data_migration(a.clone()),
        raw.clone()
            .data_migration(a.clone().requires("billing.link", 3))
            .data_migration(b.clone().requires("catalog.load", 2)),
        raw.clone()
            .data_migration(a.clone().requires("catalog.load", 2)),
    ] {
        let err = bad.validate().unwrap_err();
        assert!(err.to_string().contains("catalog.load"), "{err}");
    }
    for err in [
        pipeline.preview_data("billing.link", 3).unwrap_err(),
        pipeline.make_data("billing.link", 3).unwrap_err(),
    ] {
        assert!(err.to_string().contains("catalog.load v2"));
    }
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    pipeline.make_data("catalog.load", 2)?.unwrap();
    let last = pipeline.make_data("billing.link", 3)?.unwrap();
    let bytes = std::fs::read(&last)?;
    pipeline.check_history()?;
    // Replaying an old declaration with a new, impossible prerequisite
    // must fail instead of rewriting files or silently reordering callbacks.
    let incompatible = raw
        .data_migration(a.requires("billing.link", 3))
        .data_migration(b);
    assert!(
        incompatible
            .check_history()
            .unwrap_err()
            .to_string()
            .contains("billing.link v3")
    );
    assert_eq!(std::fs::read(&first)?, original);
    assert_eq!(std::fs::read(last)?, bytes);
    Ok(())
}

#[test]
fn author_once_check_registration_and_refuse_ambiguous_replay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let plain = schema::<Line>(path);
    let current = programs(plain.clone());
    assert!(current.preview_data(OP, 1).is_err());
    let schema_file = current.make()?.unwrap();
    let preview = current.preview_data(OP, 1)?.unwrap();
    assert_eq!(preview.version, 7);
    assert!(!preview.reversible);
    assert!(
        matches!(preview.changes.as_slice(),[MigrationChange::Data {name,version:1,source_hash:Some(_),..}] if name==OP)
    );
    assert!(current.make_data(OP, 3).is_err());
    assert_eq!(std::fs::read_dir(path)?.count(), 1);
    let file = current.make_data(OP, 1)?.unwrap();
    assert!(current.make_data(OP, 1)?.is_none());
    assert!(current.preview_data(OP, 1)?.is_none());
    assert!(plain.check_history().is_err());
    assert!(programs(current.clone()).validate().is_err());
    for bad in [
        DataMigration::new(OP, 1, &[LINE, ITEM], |db| Box::pin(link(db))).source("changed handler"),
        DataMigration::new(OP, 1, &[LINE], |db| Box::pin(link(db))).source("original handler"),
        DataMigration::new(OP, 1, &[LINE, ITEM], |db| Box::pin(link(db)))
            .source("original handler")
            .reverse(|db| Box::pin(link(db))),
    ] {
        assert!(plain.clone().data_migration(bad).check_history().is_err());
    }
    let branch = tempfile::tempdir()?;
    std::fs::copy(schema_file, branch.path().join("000001.json"))?;
    assert!(current.preview_merge(branch.path()).is_err());
    let bytes = std::fs::read(&file)?;
    assert!(!String::from_utf8_lossy(&bytes).contains("original handler"));
    let mut modified: serde_json::Value = serde_json::from_slice(&bytes)?;
    modified["after"]["models"][ITEM]["name"] = serde_json::json!("substitute");
    std::fs::write(file, serde_json::to_vec(&modified)?)?;
    assert!(current.check_history().is_err());
    Ok(())
}

async fn totals(pool: &Pool) -> Result<Vec<Option<i64>>> {
    Ok(db::query_scalar("SELECT total FROM p21_line ORDER BY id")
        .fetch_all(pool)
        .await?)
}
pub(super) async fn exercise(pool: &Pool, path: &Path) -> Result<()> {
    let old = programs(schema::<Line>(path));
    old.make()?;
    pool.migrate(&old, "apply").await?;
    db::query(
        "INSERT INTO p21_line(code,rate,quantity) VALUES ('가''나',7,2),('B',5,3),('가''나',8,4)",
    )
    .execute(pool)
    .await?;
    let file = old.make_data(OP, 1)?.unwrap();
    let bytes = std::fs::read(&file)?;
    let preview = pool.migrate(&old, "plan").await?;
    assert!(preview.contains("billing.link v1"));
    assert!(pool.migrate(&old, "apply").await.is_err());
    assert!(pool.migrate(&old, "status").await?.contains("pending"));
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM p21_item")
        .fetch_one(pool)
        .await?;
    assert_eq!(count, 0);
    let linked: i64 = db::query_scalar("SELECT COUNT(item_id) FROM p21_line")
        .fetch_one(pool)
        .await?;
    assert_eq!(linked, 0);
    db::query("UPDATE p21_line SET rate=7 WHERE id=3")
        .execute(pool)
        .await?;
    pool.migrate(&old, "apply").await?;
    assert!(pool.migrate(&old, "revert").await.is_err());
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM p21_item")
        .fetch_one(pool)
        .await?;
    assert_eq!(count, 2);
    let next = old.make_data(OP, 2)?.unwrap();
    pool.migrate(&old, "apply").await?;
    pool.migrate(&old, "apply").await?;
    assert_eq!(totals(pool).await?, [Some(14), Some(15), Some(28)]);
    db::query("UPDATE p21_line SET total=99 WHERE id=3")
        .execute(pool)
        .await?;
    assert!(pool.migrate(&old, "revert").await.is_err());
    pool.migrate(&old, "check").await?;
    assert_eq!(totals(pool).await?, [Some(14), Some(15), Some(99)]);
    db::query("UPDATE p21_line SET total=28 WHERE id=3")
        .execute(pool)
        .await?;
    pool.migrate(&old, "revert").await?;
    assert_eq!(totals(pool).await?, [None, None, None]);
    assert!(next.is_file());
    let current = programs(schema::<Current>(path));
    current.make_with(&[Upgrade::rename::<Current>("code", "sku")])?;
    pool.migrate(&current, "apply").await?;
    pool.migrate(&current, "check").await?;
    assert_eq!(totals(pool).await?, [Some(14), Some(15), Some(28)]);
    let names:Vec<String>=db::query_scalar(
        "SELECT l.sku FROM p21_line l JOIN p21_item i ON l.item_id=i.id WHERE l.version=1 AND i.name=l.sku ORDER BY l.id"
    ).fetch_all(pool).await?;
    assert_eq!(names, ["가'나", "B", "가'나"]);
    assert_eq!(std::fs::read(&file)?, bytes);
    conversions::exercise(pool, current).await
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn apply_rollback_revert_and_replay_on_an_older_snapshot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history");
    for replay in [false, true] {
        let home = tempfile::tempdir()?;
        std::fs::create_dir(home.path().join(".local"))?;
        let pool = db::Database::sqlite()
            .connect(home.path(), 1, db::Open::Apply)
            .await?;
        if replay {
            let final_model = conversions::register(programs(schema::<Current>(&path)));
            pool.migrate(&final_model, "apply").await?;
            pool.migrate(&final_model, "check").await?;
        } else {
            exercise(&pool, &path).await?;
        }
        pool.close().await;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
mod references;

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_rebuild_keeps_immediate_reference_checks() -> Result<()> {
    references::compare_replays().await
}
