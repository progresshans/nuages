//! This is part of the disposable, TLS-backed migrations=inspect harness.
use crate::{
    App, Date, Decimal, Error, JsonDocument, LocalTime, Project, Result, UtcDateTime,
    data::{Key, Model, NativeRead, UuidKey, catalog},
    db::{self, Dialect, Pool},
};

type Price = Decimal<18, 4>;

#[derive(Model)]
#[model(name = "legacy.Edition", table = "legacy_native_editions", index(code))]
struct Edition {
    id: Key<Self>,
    #[column(max_len = 24)]
    code: String,
    active: bool,
    issued_on: Date,
    reading_time: LocalTime,
    received_at: UtcDateTime,
    returned_at: Option<UtcDateTime>,
    amount: Price,
    payload: Option<JsonDocument>,
}

#[derive(Model)]
#[model(name = "legacy.WrongScale", table = "legacy_native_editions")]
struct WrongScale {
    id: Key<Self>,
    amount: Decimal<18, 2>,
}

#[derive(Model)]
#[model(name = "legacy.Clock", table = "legacy_clock")]
struct Clock {
    id: Key<Self>,
    slot: LocalTime,
}

#[derive(Model)]
#[model(name = "legacy.Receipt", table = "legacy_receipt")]
struct Receipt {
    id: UuidKey<Self>,
    external_id: String,
    metadata: JsonDocument,
}

#[derive(Model)]
#[model(name = "legacy.Quote", table = "legacy_wide_quote")]
struct Quote {
    id: Key<Self>,
    amount: crate::WideDecimal<38, 10>,
}

async fn create_decimal(pool: &Pool) -> Result<()> {
    db::query(
        "CREATE TABLE legacy_wide_quote(id BIGINT PRIMARY KEY,amount DECIMAL(38,10) NOT NULL)",
    )
    .execute(pool)
    .await?;
    db::query("INSERT INTO legacy_wide_quote (id,amount) VALUES (1,9876543210123456789012345678.0000000001),(2,-9876543210123456789012345678.0000000002)").execute(pool).await?;
    Ok(())
}

async fn external_decimal(project: &Project) -> Result<()> {
    let source = project.existing().native::<Quote>().column(Quote::AMOUNT);
    let rows = source
        .all(&Quote::query().order_by(|q| q.amount.asc()))
        .await?;
    assert_eq!(
        rows[0].amount.to_string(),
        "-9876543210123456789012345678.0000000002"
    );
    assert_eq!(
        rows[1].amount.to_string(),
        "9876543210123456789012345678.0000000001"
    );
    Ok(())
}

fn editions(project: &Project) -> NativeRead<'_, Edition> {
    let e = Edition::cols();
    project
        .existing()
        .native::<Edition>()
        .column(e.active)
        .column(e.issued_on)
        .column(e.reading_time)
        .column(e.received_at)
        .assume_utc(e.returned_at)
        .column(e.amount)
        .column(e.payload)
}

pub(super) async fn exercise(pool: &Pool, project: &Project) -> Result<()> {
    let (instant, naive, json, received, invalid_clock) = match pool.dialect() {
        Dialect::Sqlite => {
            db::query("CREATE TABLE legacy_clock (id INTEGER PRIMARY KEY, slot INTEGER NOT NULL)")
                .execute(pool)
                .await?;
            let clock = project.existing().native::<Clock>().column(Clock::SLOT);
            assert!(!clock.compare().await?.is_compatible());
            assert!(
                project
                    .existing()
                    .model::<Clock>()
                    .compare()
                    .await?
                    .is_compatible()
            );
            return Ok(());
        }
        Dialect::Postgres => (
            "TIMESTAMPTZ(6)",
            "TIMESTAMP(6)",
            "JSONB",
            "2024-02-29 20:03:04.123456+09",
            "24:00:00",
        ),
        Dialect::MySql => (
            "TIMESTAMP(6)",
            "DATETIME(6)",
            "JSON",
            "2024-02-29 11:03:04.123456",
            "25:00:00",
        ),
    };
    for sql in [
        format!(
            "CREATE TABLE legacy_native_editions (
            id BIGINT NOT NULL PRIMARY KEY, code VARCHAR(24) NOT NULL, active BOOLEAN NOT NULL,
            issued_on DATE NOT NULL, reading_time TIME(6) NOT NULL, received_at {instant} NOT NULL,
            returned_at {naive} NULL, amount DECIMAL(18,4) NOT NULL, payload {json} NULL)"
        ),
        "CREATE INDEX legacy_native_code ON legacy_native_editions(code)".into(),
        format!(
            r#"INSERT INTO legacy_native_editions VALUES
          (1,'책-1',TRUE,'1969-12-31','23:59:59.999999','{received}','1969-12-31 23:59:59.999999',
            -99999999999999.9999,'{{"title":"구름 🌙","tags":[true,null]}}'),
          (2,'BK-2',FALSE,'2024-02-29','00:00:00','2024-03-01 00:00:00',NULL,0.0001,NULL),
          (3,'BK-3',TRUE,'2024-03-01','00:00:00.000001','2024-03-02 01:02:03.456789',NULL,
            99999999999999.9999,'null')"#
        ),
        "CREATE TABLE legacy_clock(id BIGINT NOT NULL PRIMARY KEY, slot TIME(6) NOT NULL)".into(),
        format!("INSERT INTO legacy_clock VALUES(1, '{invalid_clock}')"),
    ] {
        db::query(sql).execute(pool).await?;
    }

    create_decimal(pool).await?;
    let before = catalog::read(pool).await?;
    external_decimal(project).await?;
    let mapped = editions(project);
    let check = mapped.compare().await?;
    assert!(check.is_compatible(), "{check:?}");
    // Standard storage representations have not been changed or inferred.
    assert!(
        !project
            .existing()
            .model::<Edition>()
            .compare()
            .await?
            .is_compatible()
    );
    let wrong = project
        .existing()
        .native_partial::<WrongScale>()
        .column(WrongScale::AMOUNT)
        .compare()
        .await?;
    assert!(
        wrong
            .differences
            .iter()
            .any(|reason| reason.contains("(18,2)") && reason.contains("(18,4)"))
    );
    let managed = App::new("Managed").model::<Clock>().project(".")?;
    assert!(matches!(
        managed
            .existing()
            .native::<Clock>()
            .column(Clock::SLOT)
            .compare()
            .await,
        Err(Error::Forbidden)
    ));
    assert!(
        matches!(project.existing().native::<Clock>().column(Clock::SLOT)
        .all(&Clock::query()).await, Err(Error::Schema(ref reason)) if reason.contains("legacy_clock.slot"))
    );

    let c = Edition::cols();
    let zone = project
        .existing()
        .native::<Edition>()
        .column(c.returned_at)
        .compare()
        .await?;
    assert!(zone.differences.iter().any(|r| r.contains("assume_utc")));
    let first = mapped.page(&Edition::query(), 1, 2).await?;
    assert!(first.has_next);
    assert_eq!(first.items.len(), 2);
    let one = &first.items[0];
    assert_eq!(one.id.get(), 1);
    assert_eq!(one.code, "책-1");
    assert!(one.active);
    assert_eq!(one.issued_on, "1969-12-31".parse::<Date>()?);
    assert_eq!(one.reading_time, "23:59:59.999999".parse::<LocalTime>()?);
    assert_eq!(
        one.received_at,
        "2024-02-29T11:03:04.123456Z".parse::<UtcDateTime>()?
    );
    assert_eq!(
        one.returned_at,
        Some("1969-12-31T23:59:59.999999Z".parse::<UtcDateTime>()?)
    );
    assert_eq!(one.amount.scaled(), -999_999_999_999_999_999);
    assert_eq!(one.payload.as_ref().unwrap().as_value()["title"], "구름 🌙");
    let two = &first.items[1];
    assert!(!two.active && two.payload.is_none() && two.returned_at.is_none());
    assert_eq!(two.amount.scaled(), 1);
    let last = mapped.page(&Edition::query(), 2, 2).await?;
    assert!(!last.has_next);
    let three = &last.items[0];
    assert_eq!(three.reading_time, "00:00:00.000001".parse::<LocalTime>()?);
    assert_eq!(three.amount.scaled(), 999_999_999_999_999_999);
    assert!(three.payload.as_ref().unwrap().as_value().is_null());
    let matching = Edition::filter(|e| e.active)
        .filter_expr(c.amount.lt("0.0000".parse::<Price>()?))
        .filter_expr(c.issued_on.eq(one.issued_on))
        .filter_expr(c.reading_time.eq(one.reading_time))
        .filter_expr(c.received_at.eq(one.received_at))
        .filter_expr(c.returned_at.eq(one.returned_at));
    let rows = mapped.all(&matching).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, one.id);
    let indexed = Edition::filter(|e| e.code.eq("책-1"));
    let plan = mapped.explain_page(&indexed, 1, 2).await?;
    assert!(!plan.nodes.is_empty());
    let mut selected = Vec::new();
    let n = mapped
        .stream(
            &Edition::filter(|e| e.active).order_by(|e| e.amount),
            |row| {
                selected.push(row.id.get());
                std::future::ready(Ok(()))
            },
        )
        .await?;
    assert_eq!(n, 2);
    assert_eq!(selected, [3, 1]);
    assert_eq!(before, catalog::read(pool).await?);
    db::query("ALTER TABLE legacy_native_editions ADD COLUMN extra BIGINT")
        .execute(pool)
        .await?;
    assert!(matches!(mapped.all(&matching).await, Err(Error::Schema(_))));
    if pool.dialect() == Dialect::Postgres {
        uuid_and_json(pool, project).await?;
    }
    Ok(())
}

async fn uuid_and_json(pool: &Pool, project: &Project) -> Result<()> {
    db::query("CREATE TABLE legacy_receipt(id UUID PRIMARY KEY, external_id UUID NOT NULL, metadata JSON NOT NULL)").execute(pool).await?;
    db::query(r#"INSERT INTO legacy_receipt VALUES
        ('d761cc57-5e9b-4dd5-8a5e-7dc291c24c8f', '9dcc7f3d-4d1a-4326-886e-f8072f4ffc34', '{"name":"한글"}'),
        ('fcd38abc-6217-493f-8e04-dc71d1a66856', '8c83c370-b2b5-4a5e-bbd2-bd9cf59d5689', '{"duplicate":1,"duplicate":2}')"#).execute(pool).await?;
    let receipts = project
        .existing()
        .native::<Receipt>()
        .column(Receipt::ID)
        .column(Receipt::EXTERNAL_ID)
        .column(Receipt::METADATA);
    let key = "d761cc57-5e9b-4dd5-8a5e-7dc291c24c8f".parse::<UuidKey<Receipt>>()?;
    let visible = receipts.all(&Receipt::filter(|r| r.id.eq(key))).await?;
    assert_eq!(visible.len(), 1);
    let row = &visible[0];
    assert_eq!(row.id, key);
    assert_eq!(row.external_id, "9dcc7f3d-4d1a-4326-886e-f8072f4ffc34");
    assert_eq!(row.metadata.as_value()["name"], "한글");
    assert!(
        matches!(receipts.all(&Receipt::query()).await, Err(Error::Schema(ref reason)) if reason.contains("legacy_receipt.metadata"))
    );
    Ok(())
}
