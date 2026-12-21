//! Exact arithmetic, concurrent workers and late writers on all three engines.
use crate::{
    Project,
    db::{self, Pool},
    prelude::*,
};

#[derive(Model)]
#[model(name = "online.Line", table = "bf_line")]
struct Line {
    id: Key<Self>,
    unit_price: i64,
    quantity: i64,
    total: Option<i64>,
    #[column(min = 0)]
    charge: Option<i64>,
    version: Revision,
}

#[derive(Model)]
#[model(name = "online.Adjustment", table = "bf_adjustment")]
struct Adjustment {
    id: UuidKey<Self>,
    opening_balance: i64,
    change_by: i64,
    balance: Option<i64>,
}

pub(super) fn register(app: App) -> App {
    app.model::<Line>().model::<Adjustment>()
}

fn mentions_key(message: &str, id: &str) -> bool {
    message
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
        .any(|word| word == id)
}

async fn rejects(project: &Project, plan: &BackfillPlan, id: &str) -> Result<()> {
    let Err(Error::Schema(reason)) = project.backfill_status(plan).await else {
        panic!("status accepted an out-of-range result")
    };
    assert!(mentions_key(&reason, id), "{reason}");
    let Err(Error::Schema(reason)) = project.backfill_step(plan, None, 10).await else {
        panic!("step accepted an out-of-range result")
    };
    assert!(mentions_key(&reason, id), "{reason}");
    Ok(())
}

pub(super) async fn exercise(pool: &Pool, project: &Project) -> Result<()> {
    let product = project.backfill(&Backfill::product::<Line>(
        "unit_price",
        "quantity",
        "total",
    ))?;
    for (price, units, total) in [
        (19, 3, None),
        (i64::MAX, 1, None),
        (i64::MIN, 1, None),
        (i64::MIN, 0, Some(0_i64)),
        (i64::MIN, -1, None),
    ] {
        db::query("INSERT INTO bf_line(unit_price,quantity,total) VALUES (?,?,?)")
            .bind(price)
            .bind(units)
            .bind(total)
            .execute(pool)
            .await?;
    }
    let ids: Vec<i64> = db::query_scalar("SELECT id FROM bf_line ORDER BY id")
        .fetch_all(pool)
        .await?;
    let last = ids[4].to_string();
    rejects(project, &product, &last).await?;
    let totals = || db::query_scalar::<Option<i64>>("SELECT total FROM bf_line ORDER BY id");
    assert_eq!(
        totals().fetch_all(pool).await?,
        [None, None, None, Some(0), None]
    );

    // A safe first range may commit independently. Changing the factors in
    // a later range does not authorize replacing an existing target value.
    let first = project.backfill_step(&product, None, 1).await?;
    assert_eq!(first.next.unwrap(), ids[0]);
    db::query("UPDATE bf_line SET unit_price=?,quantity=? WHERE id=?")
        .bind(i64::MAX)
        .bind(i64::MAX)
        .bind(ids[4])
        .execute(pool)
        .await?;
    rejects(project, &product, &last).await?;
    db::query("UPDATE bf_line SET unit_price=4, quantity=2, total=9 WHERE id=?")
        .bind(ids[4])
        .execute(pool)
        .await?;
    let status = project.backfill_status(&product).await?;
    assert_eq!(status.pending, 2);
    assert_eq!(status.first_mismatch.unwrap(), ids[4]);
    assert!(matches!(
        project.backfill_step(&product, first.next, 8).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(
        totals().fetch_all(pool).await?,
        [Some(57), None, None, Some(0), Some(9)]
    );

    db::query("UPDATE bf_line SET total=8 WHERE id=?")
        .bind(ids[4])
        .execute(pool)
        .await?;
    let resumed = project.backfill(&Backfill::named_product(
        "online.Line",
        "unit_price",
        "quantity",
        "total",
    ))?;
    assert_eq!(resumed.fingerprint(), product.fingerprint());
    let (left, right) = tokio::join!(
        project.backfill_step(&product, first.next, 8),
        project.backfill_step(&resumed, first.next, 8),
    );
    assert_eq!(left?.filled + right?.filled, 2);
    assert!(project.backfill_status(&product).await?.is_complete());
    let rows: Vec<(i64, i64, i64, i64)> =
        db::query_as("SELECT unit_price,quantity,total,version FROM bf_line ORDER BY id")
            .fetch_all(pool)
            .await?;
    for (price, quantity, total, version) in rows {
        assert_eq!(Some(total), price.checked_mul(quantity));
        assert_eq!(version, 1);
    }
    // Adjacent i64 values this large would compare equal after conversion
    // to a double. Reconciliation must detect even this one-unit mismatch.
    let adjust = |value: i64| {
        db::query("UPDATE bf_line SET total=? WHERE id=?")
            .bind(value)
            .bind(ids[1])
    };
    adjust(i64::MAX - 1).execute(pool).await?;
    let status = project.backfill_status(&product).await?;
    assert_eq!(status.first_mismatch.unwrap(), ids[1]);
    assert!(matches!(
        project.backfill_step(&product, None, 5).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(totals().fetch_all(pool).await?[1], Some(i64::MAX - 1));
    adjust(i64::MAX).execute(pool).await?;

    let limited = project.backfill(&Backfill::product::<Line>(
        "unit_price",
        "quantity",
        "charge",
    ))?;
    rejects(project, &limited, &ids[2].to_string()).await?;
    assert!(
        db::query("SELECT id FROM bf_line WHERE charge IS NOT NULL")
            .fetch_optional(pool)
            .await?
            .is_none()
    );
    sums(pool, project).await
}

async fn sums(pool: &Pool, project: &Project) -> Result<()> {
    let early = "10b7f393-7242-4813-92b4-f379a2fcd5f9";
    let late = "acdb04e4-cd76-47c4-b47b-17ea3efb65b0";
    let sum = project.backfill(&Backfill::sum::<Adjustment>(
        "opening_balance",
        "change_by",
        "balance",
    ))?;
    let add = |key: &str, start: i64, delta: i64| {
        db::query("INSERT INTO bf_adjustment(id,opening_balance,change_by) VALUES (?,?,?)")
            .bind(key)
            .bind(start)
            .bind(delta)
    };
    let repair = |key: &str, start: i64| {
        db::query("UPDATE bf_adjustment SET opening_balance=? WHERE id=?")
            .bind(start)
            .bind(key)
    };
    add(late, i64::MAX, 1).execute(pool).await?;
    rejects(project, &sum, late).await?;
    repair(late, i64::MAX - 1).execute(pool).await?;
    let first = project.backfill_step(&sum, None, 1).await?;
    assert_eq!(first.next.unwrap().to_string(), late);

    // SQLite can round MIN - 1 back to MIN. This UUID was also inserted
    // behind the cursor, so only a full reconciliation will see it.
    add(early, i64::MIN, -1).execute(pool).await?;
    assert_eq!(project.backfill_step(&sum, first.next, 2).await?.scanned, 0);
    rejects(project, &sum, early).await?;
    repair(early, i64::MIN + 1).execute(pool).await?;
    assert_eq!(project.backfill_step(&sum, None, 2).await?.filled, 1);
    let values: Vec<i64> = db::query_scalar("SELECT balance FROM bf_adjustment ORDER BY id")
        .fetch_all(pool)
        .await?;
    assert_eq!(values, [i64::MIN, i64::MAX]);
    assert!(project.backfill_status(&sum).await?.is_complete());
    // A later update cannot hide an invalid expression behind a populated
    // target. Do not narrow either existing value to make it appear valid.
    repair(early, i64::MIN).execute(pool).await?;
    rejects(project, &sum, early).await?;
    repair(early, i64::MIN + 1).execute(pool).await?;
    assert!(project.backfill_status(&sum).await?.is_complete());
    Ok(())
}

#[cfg(feature = "sqlite")]
pub(super) async fn late_overflow(pool: &Pool, project: &Project) -> Result<()> {
    use super::super::WINDOW;
    let plan = project.backfill(&Backfill::product::<Line>(
        "unit_price",
        "quantity",
        "total",
    ))?;
    db::query(
        "WITH RECURSIVE lines(n) AS (
           VALUES(0) UNION ALL SELECT n+1 FROM lines WHERE n < ?
         )
         INSERT INTO bf_line(unit_price,quantity)
         SELECT CASE WHEN n=? THEN ? ELSE n END,2 FROM lines ORDER BY n",
    )
    .bind(i64::from(WINDOW))
    .bind(i64::from(WINDOW))
    .bind(i64::MIN)
    .execute(pool)
    .await?;
    let last: i64 = db::query_scalar("SELECT MAX(id) FROM bf_line")
        .fetch_one(pool)
        .await?;
    assert!(matches!(
        project.backfill_step(&plan, None, 2 * WINDOW).await,
        Err(Error::Schema(ref reason)) if mentions_key(reason, &last.to_string())
    ));
    let pending: i64 = db::query_scalar("SELECT COUNT(*) FROM bf_line WHERE total IS NULL")
        .fetch_one(pool)
        .await?;
    assert_eq!(pending, i64::from(WINDOW) + 1);
    Ok(())
}
