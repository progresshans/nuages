//! Consecutive reversals across different tables. MySQL can reprint a
//! negative minimum only on the table it happens to alter.
use super::{Error, Key, Migrations, Model, Pool, Result, db, rejected};

macro_rules! stock {
    ($name:ident, $model:literal, $table:literal,$minimum:literal $(,$key:meta)?) => {
        #[derive(Model)]
        #[model(name=$model,table=$table $(,$key)?)]
        struct $name {
            id: Key<Self>,
            #[column(min = $minimum)]
            units: i64,
        }
    };
}

stock!(Queue, "chain.Queue", "ck_queue", 0);
stock!(Ordered, "chain.Queue", "ck_queue", 0, index(units));
stock!(Balance, "chain.Balance", "ck_balance", -3);
stock!(Capped, "chain.Balance", "ck_balance", -3, check(units <= 3));
stock!(Reserve, "chain.Reserve", "ck_reserve", -5);

fn with_stock<A: Model, B: Model>(base: &Migrations) -> Migrations {
    Migrations {
        path: base.path.clone(),
        modules: base.modules.clone(),
        models: base.models.clone(),
    }
    .model::<A>()
    .model::<B>()
    .model::<Reserve>()
}

pub(super) async fn exercise(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    let initial = with_stock::<Queue, Balance>(base);
    initial.make()?;
    pool.migrate(&initial, "apply").await?;
    db::query("INSERT INTO ck_balance(units) VALUES(-3)")
        .execute(pool)
        .await?;
    // Capture the real predecessor seen by an older deployment. Its first
    // reversible edit touched the queue only, so it kept this fingerprint.
    let legacy: Option<(i64, String)> = if pool.dialect() == db::Dialect::MySql {
        Some(
            db::query_as(
                "SELECT id,catalog_checksum FROM nuages_migrations ORDER BY id DESC LIMIT 1",
            )
            .fetch_one(pool)
            .await?,
        )
    } else {
        None
    };

    with_stock::<Ordered, Balance>(base).make()?;
    let current = with_stock::<Ordered, Capped>(base);
    current.make()?;
    pool.migrate(&current, "apply").await?;
    rejected(pool, "UPDATE ck_balance SET units=4").await;
    pool.migrate(&current, "revert").await?;
    pool.migrate(&current, "status").await?;
    db::query("UPDATE ck_balance SET units=4")
        .execute(pool)
        .await?;
    rejected(pool, "UPDATE ck_balance SET units=-4").await;
    pool.migrate(&current, "revert").await?;
    pool.migrate(&current, "status").await?;
    let value: i64 = db::query_scalar("SELECT units FROM ck_balance")
        .fetch_one(pool)
        .await?;
    assert_eq!(value, 4);
    db::query("UPDATE ck_balance SET units=2")
        .execute(pool)
        .await?;
    pool.migrate(&current, "apply").await?;
    pool.migrate(&current, "check").await?;
    rejected(pool, "UPDATE ck_balance SET units=4").await;
    if let Some((id, hash)) = legacy {
        legacy_replay(pool, &current, id, &hash).await?;
    }
    Ok(current)
}

async fn legacy_replay(pool: &Pool, current: &Migrations, id: i64, original: &str) -> Result<()> {
    // An extra object must still prevent a revert on the active catalog.
    db::query("CREATE INDEX ck_unmanaged ON ck_balance(units)")
        .execute(pool)
        .await?;
    assert!(matches!(
        pool.migrate(current, "revert").await,
        Err(Error::Schema(_))
    ));
    db::query("DROP INDEX ck_unmanaged ON ck_balance")
        .execute(pool)
        .await?;
    pool.migrate(current, "revert").await?;

    // Substitute a real but wrong predecessor: this one still contains
    // the queue index. The reverse DDL commits, but its marker must remain.
    let wrong: String =
        db::query_scalar("SELECT catalog_checksum FROM nuages_migrations ORDER BY id DESC LIMIT 1")
            .fetch_one(pool)
            .await?;
    let replace = |hash: &str| {
        db::query("UPDATE nuages_migrations SET catalog_checksum=? WHERE id=?")
            .bind(hash)
            .bind(id)
    };
    replace(&wrong).execute(pool).await?;
    assert!(matches!(
        pool.migrate(current, "revert").await,
        Err(Error::Schema(_))
    ));
    let state: String =
        db::query_scalar("SELECT status FROM nuages_migrations ORDER BY id DESC LIMIT 1")
            .fetch_one(pool)
            .await?;
    assert_eq!(state, "reverting");
    // Restoring the original mixed spelling must allow a new connection to
    // resume the same operation and publish the current raw catalog.
    replace(original).execute(pool).await?;
    pool.migrate(current, "revert").await?;
    pool.migrate(current, "status").await?;
    rejected(pool, "UPDATE ck_balance SET units=-4").await;
    pool.migrate(current, "apply").await?;
    pool.migrate(current, "check").await?;
    rejected(pool, "UPDATE ck_balance SET units=4").await;
    Ok(())
}
