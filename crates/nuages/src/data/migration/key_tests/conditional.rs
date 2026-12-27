//! The same book and reader may recur in closed records. Reusing a
//! currently held slot is forbidden even when two writers race.
use super::{Dialect, Error, Key, Migrations, Model, Pool, Result, db};
use crate::data::{MigrationChange, catalog};

macro_rules! slots {
    ($model:ident $(,$key:meta)*) => {
        #[derive(Model)]
        #[model(name="library.Slot",table="conditional_slot",index(book) $(,$key)*)]
        struct $model {
            id: Key<Self>,
            branch: i64,
            book: i64,
            #[column(max_len=40)]
            card: String,
            active: bool,
            returned: Option<i64>,
        }
    }
}
slots!(Old);
slots!(
    Current,
    unique_if(branch, book, returned.is_null()),
    unique_if(card, active)
);

#[derive(Model)]
#[model(name="library.Hold",table="conditional_hold",unique_if(book, !released))]
struct NewHold {
    id: Key<Self>,
    book: i64,
    released: bool,
}

async fn last(pool: &Pool) -> Result<i64> {
    Ok(db::query_scalar("SELECT MAX(id) FROM nuages_migrations")
        .fetch_one(pool)
        .await?)
}

async fn conflict(pool: &Pool, migrations: &Migrations, operation: &str) -> Result<()> {
    let Err(Error::Schema(reason)) = pool.migrate(migrations, operation).await else {
        panic!("expected duplicate preflight on {operation}");
    };
    assert!(
        reason.contains("conditional_slot")
            && reason.contains("returned")
            && !reason.contains("reader-"),
        "{reason}"
    );
    Ok(())
}

async fn duplicate(pool: &Pool, sql: &'static str) {
    assert!(matches!(
        db::query(sql).execute(pool).await.map_err(Error::from),
        Err(Error::Duplicate)
    ));
}

// Simulate one external schema edit. SQLite can reject CREATE on a
// different pooled connection whose cached schema still has this name.
async fn replace_index(pool: &Pool, name: &str, definition: String) -> Result<()> {
    let mut edit = pool.begin_write().await?;
    db::query(format!("DROP INDEX \"{name}\""))
        .execute(&mut edit)
        .await?;
    db::query(definition).execute(&mut edit).await?;
    edit.commit().await?;
    Ok(())
}

pub(in crate::data::migration) async fn exercise(pool: &Pool, base: &Migrations) -> Result<()> {
    let old = base.clone().model::<Old>();
    let original = old.make()?.unwrap();
    let bytes = std::fs::read(&original)?;
    assert!(!String::from_utf8_lossy(&bytes).contains("conditional_unique"));
    pool.migrate(&old, "apply").await?;
    db::query(
        "INSERT INTO conditional_slot(branch,book,card,active,returned) VALUES
        (1,7,'reader-a',1,NULL), (1,7,'reader-b',1,NULL), (1,7,'reader-a',0,5),
        (2,7,'reader-c',1,NULL)",
    )
    .execute(pool)
    .await?;
    let first = last(pool).await?;
    let indexed = base.clone().model::<Current>();
    let preview = indexed.preview()?.unwrap();
    assert!(preview.reversible && preview.changes.len() == 2);
    assert!(preview.changes.iter().all(|change| matches!(
        change,
        MigrationChange::AlterConditionalUnique { add: true, .. }
    )));
    let next = indexed.make()?.unwrap();
    let new_bytes = std::fs::read(&next)?;
    let plan = indexed.constraints(pool.dialect())?;
    let slots = &plan.models["library.Slot"];
    assert!(plan.model_supports_partial_index && slots.unique.is_empty());
    assert_eq!(slots.conditional_unique.len(), 2);
    assert_eq!(slots.indexes.len(), 1);
    if pool.dialect() == Dialect::MySql {
        assert!(!plan.engine_supports_partial_index);
        let before = catalog::read(pool).await?;
        for operation in ["plan", "apply"] {
            let Err(Error::Schema(why)) = pool.migrate(&indexed, operation).await else {
                panic!("MySQL must refuse conditional indexes before DDL");
            };
            assert!(why.contains("MySQL") && why.contains("unique_if"), "{why}");
        }
        assert_eq!(last(pool).await?, first);
        assert_eq!(before, catalog::read(pool).await?);
        return Ok(());
    }
    assert!(plan.engine_supports_partial_index);
    conflict(pool, &indexed, "plan").await?;
    conflict(pool, &indexed, "apply").await?;
    assert_eq!(last(pool).await?, first);
    assert_eq!(
        db::query_scalar::<i64>("SELECT COUNT(*) FROM conditional_slot")
            .fetch_one(pool)
            .await?,
        4
    );
    // The owner, not the migration, decides which old record is closed.
    db::query("UPDATE conditional_slot SET returned=6,active=0 WHERE card='reader-b'")
        .execute(pool)
        .await?;
    pool.migrate(&indexed, "apply").await?;
    plan.verify(pool, &indexed).await?;
    assert_eq!(last(pool).await?, first + 1);
    duplicate(
        pool,
        "UPDATE conditional_slot SET returned=NULL WHERE card='reader-b'",
    )
    .await;
    duplicate(
        pool,
        "UPDATE conditional_slot SET active=1 WHERE returned=5",
    )
    .await;
    db::query(
        "INSERT INTO conditional_slot(branch,book,card,active,returned) VALUES(1,7,'reader-d',0,7)",
    )
    .execute(pool)
    .await?;

    // Keep the name, key and uniqueness while reversing the predicate.
    // A catalog check based solely on column names would accept this.
    let schema = indexed.schema()?;
    let table = &schema.models["library.Slot"];
    let key = table
        .conditional_unique
        .iter()
        .find(|key| key.columns[0] == "card")
        .unwrap();
    let (name, correct) = key.create(table, pool.dialect());
    replace_index(
        pool,
        &name,
        format!("CREATE UNIQUE INDEX \"{name}\" ON conditional_slot (card) WHERE active=0"),
    )
    .await?;
    assert!(matches!(
        plan.verify(pool, &indexed).await,
        Err(Error::Schema(_))
    ));
    replace_index(pool, &name, correct).await?;
    plan.verify(pool, &indexed).await?;

    pool.migrate(&indexed, "revert").await?;
    assert_eq!(last(pool).await?, first);
    super::verify_index(pool, "conditional_slot", "book", true).await?;
    db::query("UPDATE conditional_slot SET returned=NULL WHERE card='reader-b'")
        .execute(pool)
        .await?;
    conflict(pool, &indexed, "apply").await?;
    db::query("UPDATE conditional_slot SET returned=8 WHERE card='reader-b'")
        .execute(pool)
        .await?;
    pool.migrate(&indexed, "apply").await?;
    assert_eq!(std::fs::read(&original)?, bytes);
    assert_eq!(std::fs::read(next)?, new_bytes);
    assert_eq!(
        db::query_scalar::<i64>("SELECT COUNT(*) FROM conditional_slot")
            .fetch_one(pool)
            .await?,
        5
    );

    // A new table declares its conditional index in the first snapshot.
    let fresh = indexed.model::<NewHold>();
    fresh.make()?;
    pool.migrate(&fresh, "apply").await?;
    fresh
        .constraints(pool.dialect())?
        .verify(pool, &fresh)
        .await?;
    db::query("INSERT INTO conditional_hold(book,released) VALUES(8,1),(8,1),(8,0)")
        .execute(pool)
        .await?;
    duplicate(
        pool,
        "INSERT INTO conditional_hold(book,released) VALUES(8,0)",
    )
    .await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn conditional_keys_preserve_data_and_reject_predicate_drift() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 2, db::Open::Apply)
        .await?;
    let migrations = Migrations::new(root.path().join("migrations"));
    let result = exercise(&pool, &migrations).await;
    pool.close().await;
    result
}
