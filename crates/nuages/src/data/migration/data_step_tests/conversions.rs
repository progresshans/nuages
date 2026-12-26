//! A separate destination lets a deployment verify and switch readers
//! without discarding the source representation.
use super::{DataMigration, MigrationChange, Migrations};
use crate::{
    Date, Decimal, Error, Result, UtcDateTime,
    data::{Key, Model},
    db::{self, Pool},
};

const MODEL: &str = "sales.Quote";
const OP: &str = "sales.convert";

#[derive(Model)]
#[model(name = "sales.Quote", table = "sale_quote")]
struct Before {
    id: Key<Self>,
    raw_price: Option<Decimal<6, 3>>,
    raw_count: Option<String>,
    raw_time: Option<String>,
}

#[derive(Model)]
#[model(name = "sales.Quote", table = "sale_quote")]
struct Staged {
    id: Key<Self>,
    raw_price: Option<Decimal<6, 3>>,
    raw_count: Option<String>,
    raw_time: Option<String>,
    price: Option<Decimal<5, 2>>,
    quantity: Option<i64>,
    instant: Option<UtcDateTime>,
    #[column(max_len = 10)]
    printed: Option<String>,
    day: Option<Date>,
}

const CONVERSIONS: [(&str, &str); 5] = [
    ("raw_price", "price"),
    ("raw_count", "quantity"),
    ("raw_time", "instant"),
    ("price", "printed"),
    ("instant", "day"),
];

pub(super) fn register(base: Migrations) -> Migrations {
    let mut current = base.model::<Staged>();
    for (i, (from, to)) in CONVERSIONS.into_iter().enumerate() {
        current = current.data_migration(DataMigration::convert(OP, i as u32 + 1, MODEL, from, to));
    }
    current
}

async fn reject(pool: &Pool, model: &Migrations, id: i64, reason: &str) -> Result<()> {
    let status = pool.migrate(model, "status").await?;
    for command in ["plan", "apply"] {
        let Err(Error::Schema(message)) = pool.migrate(model, command).await else {
            panic!("missing conversion failure during {command}");
        };
        assert!(
            message.contains(&format!("row id {id}:")) && message.contains(reason),
            "{message}"
        );
        assert!(!message.contains("12341") && !message.contains("secret"));
        assert_eq!(pool.migrate(model, "status").await?, status);
    }
    Ok(())
}

pub(super) async fn exercise(pool: &Pool, base: Migrations) -> Result<()> {
    let old = base.clone().model::<Before>();
    let schema = old.make()?.unwrap();
    let bytes = std::fs::read(&schema)?;
    pool.migrate(&old, "apply").await?;
    db::query(
        "INSERT INTO sale_quote(raw_price, raw_count, raw_time)
        VALUES (-12340, '-7', '1969-12-31T09:00:00+09:00')",
    )
    .execute(pool)
    .await?;
    // Put the failure after one complete batch of old rows.
    let mut blanks = db::query("INSERT INTO sale_quote(raw_price) VALUES (NULL)");
    blanks.push(",(NULL)".repeat(254));
    blanks.execute(pool).await?;
    db::query(
        "INSERT INTO sale_quote(raw_price, raw_count, raw_time)
        VALUES (12341, 'secret', '2024-01-01T00:00:00.0000001Z')",
    )
    .execute(pool)
    .await?;
    let last: i64 = db::query_scalar("SELECT MAX(id) FROM sale_quote")
        .fetch_one(pool)
        .await?;
    let current = register(base);
    current.make()?;
    pool.migrate(&current, "apply").await?;

    let preview = current.preview_data(OP, 1)?.unwrap();
    assert_eq!(preview.version, 7);
    assert!(
        matches!(preview.changes.as_slice(), [MigrationChange::ConvertColumn { model, from, to, .. }] if model == MODEL && from == "raw_price" && to == "price")
    );
    current.make_data(OP, 1)?;
    reject(pool, &current, last, "fractional digits").await?;
    let count: i64 = db::query_scalar("SELECT COUNT(price) FROM sale_quote")
        .fetch_one(pool)
        .await?;
    assert_eq!(count, 0);
    db::query("UPDATE sale_quote SET raw_price=12340 WHERE id=?")
        .bind(last)
        .execute(pool)
        .await?;
    let plan = pool.migrate(&current, "plan").await?;
    assert!(plan.contains("raw_price") && plan.contains("price"));
    let count: i64 = db::query_scalar("SELECT COUNT(price) FROM sale_quote")
        .fetch_one(pool)
        .await?;
    assert_eq!(count, 0);
    pool.migrate(&current, "apply").await?;
    assert!(pool.migrate(&current, "revert").await.is_err());

    current.make_data(OP, 2)?;
    reject(pool, &current, last, "signed integer").await?;
    db::query("UPDATE sale_quote SET raw_count='7', quantity=8 WHERE id=?")
        .bind(last)
        .execute(pool)
        .await?;
    reject(pool, &current, last, "different value").await?;
    let amounts: Vec<i64> =
        db::query_scalar("SELECT quantity FROM sale_quote WHERE quantity IS NOT NULL")
            .fetch_all(pool)
            .await?;
    assert_eq!(amounts, [8]);
    // A matching value from dual writes must be accepted unchanged.
    db::query("UPDATE sale_quote SET quantity=7 WHERE id=?")
        .bind(last)
        .execute(pool)
        .await?;
    pool.migrate(&current, "apply").await?;

    current.make_data(OP, 3)?;
    reject(pool, &current, last, "timestamp").await?;
    db::query("UPDATE sale_quote SET raw_time='1970-01-01T00:00:00Z' WHERE id=?")
        .bind(last)
        .execute(pool)
        .await?;
    current.make_data(OP, 4)?;
    current.make_data(OP, 5)?;
    pool.migrate(&current, "apply").await?;
    pool.migrate(&current, "apply").await?;
    let rows: Vec<(i64, i64, i64, String)> = db::query_as(
        "SELECT raw_price,price,quantity,printed FROM sale_quote WHERE raw_price IS NOT NULL ORDER BY id",
    ).fetch_all(pool).await?;
    assert_eq!(
        rows,
        [
            (-12340, -1234, -7, "-12.34".into()),
            (12340, 1234, 7, "12.34".into())
        ]
    );
    let dates: Vec<(String, i64, i64)> = db::query_as(
        "SELECT raw_time,instant,day FROM sale_quote WHERE raw_time IS NOT NULL ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    assert_eq!(
        dates,
        [
            ("1969-12-31T09:00:00+09:00".into(), -86_400_000_000, -1),
            ("1970-01-01T00:00:00Z".into(), 0, 0)
        ]
    );
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM sale_quote WHERE price IS NULL AND quantity IS NULL AND instant IS NULL AND printed IS NULL AND day IS NULL").fetch_one(pool).await?;
    assert_eq!(count, 255);
    assert_eq!(std::fs::read(schema)?, bytes);
    pool.migrate(&current, "check").await?;
    Ok(())
}

#[test]
fn committed_columns_are_checked_before_reading_rows_or_replaying_history() -> Result<()> {
    let home = tempfile::tempdir()?;
    let historical = Migrations::new(home.path()).model::<Staged>();
    historical.make()?;
    let program = |from, to| {
        historical
            .clone()
            .data_migration(DataMigration::convert(OP, 1, MODEL, from, to))
    };
    for (from, to) in [
        ("id", "price"),
        ("price", "id"),
        ("price", "price"),
        ("missing", "price"),
        ("instant", "quantity"),
    ] {
        assert!(program(from, to).preview_data(OP, 1).is_err());
    }
    program("raw_price", "price").make_data(OP, 1)?;
    assert!(program("quantity", "price").check_history().is_err());
    let callback = DataMigration::new(OP, 1, &[MODEL], |_| Box::pin(async { Ok(()) }));
    assert!(historical.data_migration(callback).check_history().is_err());
    Ok(())
}
