//! Inspect the external types as well as the ORM-visible values. Run after
//! the read-only catalog exercises on the same disposable server database.
use super::*;
use crate::data::{DataMigration, Date, Decimal, Entity, Key, LocalTime, Model, UtcDateTime};

mod bridge;
mod identifiers;
mod wide;

type Price = Decimal<18, 4>;

#[derive(Model)]
#[model(name = "archive.Receipt", table = "archive_receipt")]
struct Legacy {
    id: Key<Self>,
    price: Price,
}

#[derive(Model)]
#[model(name = "archive.Receipt", table = "archive_receipt")]
struct UnsafeSwitch {
    id: Key<Self>,
    #[column(native)]
    price: Price,
}

#[derive(Model)]
#[model(name = "archive.Receipt", table = "archive_receipt")]
struct Receipt {
    id: Key<Self>,
    price: Price,
    #[column(native)]
    amount: Option<Price>,
}

#[derive(Model)]
#[model(name = "archive.Pickup", table = "archive_pickup", index(day),
        check(confirmed == false || received.is_not_null()))]
struct Pickup {
    id: Key<Self>,
    #[column(native)]
    day: Date,
    #[column(native)]
    slot: LocalTime,
    #[column(native)]
    received: Option<UtcDateTime>,
    #[column(native, default = false)]
    confirmed: bool,
    #[column(native)]
    price: Price,
    #[column(on_delete = Restrict)]
    receipt: crate::data::Ref<Receipt>,
}

pub(super) async fn exercise(pool: &Pool, base: &impl Fn() -> App, root: &Path) -> Result<()> {
    let old = base().model::<Legacy>().project(root)?;
    let initial = old.migrations().make()?.unwrap();
    let bytes = std::fs::read(&initial)?;
    assert!(!String::from_utf8_lossy(&bytes).contains("\"native\""));
    old.migration_command("apply").await?;
    let app = old.start().await?;
    let mut tx = app.transaction().await?;
    let amount: Price = "-99999999999999.9999".parse()?;
    let old_id = tx.insert(vec![Legacy::PRICE.set(amount)]).await?.id;
    tx.commit().await?;
    app.close().await;

    let unsafe_switch = base().model::<UnsafeSwitch>().project(root)?;
    assert!(matches!(
        unsafe_switch.migrations().make(),
        Err(Error::Schema(_))
    ));
    assert_eq!(std::fs::read(&initial)?, bytes);

    let site = wide::register(identifiers::register(base()))
        .model::<bridge::Change>()
        .model::<Receipt>()
        .model::<Pickup>()
        .data_migration(DataMigration::convert(
            "archive.price",
            1,
            Receipt::NAME,
            "price",
            "amount",
        ))
        .project(root)?;
    site.migrations().make()?.unwrap();
    site.migrations().make_data("archive.price", 1)?.unwrap();
    identifiers::install(&site, pool).await?;
    site.migration_command("apply").await?;
    let catalog = read(pool).await?;
    let columns = &catalog[Pickup::TABLE].columns;
    let types = columns
        .iter()
        .map(|f| f.data_type.as_str())
        .collect::<Vec<_>>();
    let expected = match pool.dialect() {
        Dialect::Postgres => ["date", "time", "timestamptz", "boolean", "numeric"],
        Dialect::MySql => ["date", "time", "datetime", "tinyint", "decimal"],
        Dialect::Sqlite => ["integer"; 5],
    };
    assert_eq!(&types[1..=5], &expected);
    let date_index = catalog[Pickup::TABLE]
        .indexes
        .iter()
        .find(|index| index.plain && index.columns == ["day"])
        .expect("declared day index in the installed catalog");
    let app = site.start().await?;
    identifiers::exercise(&site, &app, pool).await?;
    bridge::exercise(&site, &app, pool.dialect()).await?;
    Box::pin(wide::exercise(&site, &app, pool)).await?;
    let mut tx = app.transaction().await?;
    let receipt = tx.one(&Receipt::query()).await?;
    assert_eq!(old_id.to_string(), receipt.id.to_string());
    assert_eq!(receipt.price, amount);
    assert_eq!(receipt.amount, Some(amount));
    let day: Date = "1969-12-31".parse()?;
    let slot: LocalTime = "23:59:59.999999".parse()?;
    let stamp: UtcDateTime = "1969-12-31T23:59:59.999999Z".parse()?;
    let c = Pickup::cols();
    let quote: Price = "32.1009".parse()?;
    let row = tx
        .insert(vec![
            c.receipt.set(crate::data::Ref::new(receipt.id)),
            c.day.set(day),
            c.slot.set(slot),
            c.price.set(quote),
            c.received.set(Some(stamp)),
        ])
        .await?;
    assert_eq!(
        (row.day, row.slot, row.received, row.price),
        (day, slot, Some(stamp), quote)
    );
    assert!(!row.confirmed);
    let all = Pickup::query();
    let now = tx
        .update(
            &all,
            row.id,
            None,
            vec![
                c.price
                    .set_expr(c.price.expr() + "0.0001".parse::<Price>()?),
                c.confirmed.set(true),
            ],
        )
        .await?;
    assert_eq!(now.price.to_string(), "32.1010");
    let updated = all.refine(c.day.eq(day) & c.confirmed.eq(true) & c.price.gt(quote));
    let projected = updated
        .project((c.day, c.slot, c.received, c.price))
        .all(&mut tx)
        .await?;
    assert_eq!(projected, [(day, slot, Some(stamp), now.price)]);
    assert_eq!(
        tx.grouped(updated.clone().group_by_expr(c.day), c.price.sum())
            .await?,
        [(day, Some(now.price))]
    );
    let receipts = Receipt::query();
    let joined = updated
        .project(c.slot)
        .select_related(c.receipt, receipts.project(Receipt::AMOUNT))?
        .page(&mut tx, 1, 10)
        .await?;
    assert_eq!(joined.items, [(slot, Some(Some(amount)))]);
    tx.update(
        &all,
        row.id,
        None,
        vec![c.confirmed.set(false), c.received.set(None)],
    )
    .await?;
    let later: UtcDateTime = "9999-12-31T23:59:59.999999Z".parse()?;
    assert_eq!(
        tx.set_many(&all, c.received, vec![(row.id, Some(later))])
            .await?,
        1
    );
    assert_eq!(
        tx.one(&all.refine(c.received.eq(Some(later))))
            .await?
            .received,
        Some(later)
    );
    tx.commit().await?;
    Box::pin(selective_day(&app, pool.dialect(), &row, &date_index.name)).await?;
    app.close().await;
    assert_eq!(std::fs::read(&initial)?, bytes);
    Ok(())
}

// A single pre-epoch pickup among 4,096 later days. Check the actual
// predicate, index and returned row. Statistics and planner costs vary,
// so report which access path this server chose without prescribing it.
async fn selective_day(
    app: &crate::Application,
    engine: Dialect,
    sample: &Pickup,
    index: &str,
) -> Result<()> {
    let c = Pickup::cols();
    let mut write = app.transaction().await?;
    for batch in 0..8 {
        let mut records = Vec::with_capacity(512);
        for day in 0..512 {
            records.push(vec![
                c.receipt.set(sample.receipt),
                c.day.set(Date::from_raw(batch * 512 + day)?),
                c.slot.set(sample.slot),
                c.price.set(sample.price),
            ]);
        }
        assert_eq!(write.insert_many(records).await?, 512);
    }
    write.commit().await?;

    let mut tx = app.snapshot().await?;
    let all = Pickup::query();
    let lookup = all.refine(c.day.eq(sample.day));
    let sql = tx.preview_count(&lookup)?;
    assert!(
        sql.sql.contains("\"day\" = "),
        "convert only the bound date"
    );
    let plan = tx.explain_count(&lookup).await?;
    assert_eq!(plan.bind_count, 1);
    assert!(plan.nodes.iter().any(|step| step.table.is_some()));
    let rows = tx.count(&all).await?;
    let matched = tx.count(&lookup).await?;
    assert_eq!((rows, matched), (4097, 1));
    assert_eq!(tx.one(&lookup).await?.id, sample.id);
    tx.commit().await?;

    if std::env::var("NUAGES_NATIVE_EXPLAIN").as_deref() == Ok("1") {
        let used = plan
            .nodes
            .iter()
            .any(|node| node.index.as_deref() == Some(index));
        let report = serde_json::json!({
            "engine": engine.name(), "index": index,
            "used": used, "rows": rows, "matched": matched, "plan": plan,
        });
        println!("\nnative-date-plan {report}");
    }
    Ok(())
}
