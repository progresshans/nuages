//! The reference endpoint only exists in the isolated workload. Compare the
//! same HTTP, session, schema, snapshot and ranking work, varying how the
//! visible orders load quantity totals and current catalog names.
use std::{collections::HashSet, sync::atomic::AtomicUsize};

use nuages::{Client, prelude::*};
use schemars::generate::SchemaSettings;
use serde_json::json;
use shop_app::{
    catalog::NamedRef,
    models::*,
    spending::{Expense, Report, Total},
};

use super::{Fixture, Order, RUNS, Samples};

pub(super) fn reference() -> Route {
    Route::get(
        "shop.reference_spending",
        "/api/organizations/{org}/reference-spending/",
        || {
            let mut schema = SchemaSettings::draft2020_12();
            schema.inline_subschemas = true;
            schema.meta_schema = None;
            schema
                .into_generator()
                .into_root_schema_for::<Report>()
                .to_value()
        },
        by_order,
    )
    .paged()
}

async fn by_order(ctx: Context) -> Result<Response> {
    let mut cmd = ctx.snapshot().await?;
    let member = cmd
        .membership(
            ctx.path_key::<Organization>("org")?,
            Membership::USER,
            Membership::ACTIVE,
        )
        .await?;
    let page = ctx.page()?;
    let orders = Query::new(Purchase::BUYER.eq(member.user)).order_by(Purchase::TOTAL_MINOR.desc());
    let mut totals = Vec::new();
    for (currency, (count, amount)) in cmd
        .grouped(
            orders.group_by(Purchase::CURRENCY),
            (Purchase::ID.count(), Purchase::TOTAL_MINOR.sum()),
        )
        .await?
    {
        totals.push(Total {
            currency,
            orders: count.to_string(),
            total_minor: amount.ok_or(Error::Storage)?.to_string(),
        });
    }
    let ranked = cmd
        .ranked_page(
            orders
                .project((
                    Purchase::ID,
                    Purchase::TOTAL_MINOR,
                    Purchase::BUYER_ACKNOWLEDGED,
                ))
                .partition_by(Purchase::CURRENCY, Ranking::Rank),
            page,
            20,
        )
        .await?;
    let catalog = Query::new(Filter::all()).order_by(Product::ID.asc());
    let lines = Query::new(Filter::all());
    let mut items = Vec::new();
    for row in ranked.items {
        let (id, amount, acknowledged) = row.value;
        let units = cmd
            .aggregate(
                &Query::new(Line::PURCHASE.belongs_to(id)),
                Line::QUANTITY.sum(),
            )
            .await?
            .ok_or(Error::Storage)?;
        let products = cmd
            .prefetch_through(
                &orders,
                &[id],
                &lines,
                Line::PURCHASE,
                Line::PRODUCT,
                catalog.project((Product::ID, Product::NAME)),
            )
            .await?
            .remove(&id)
            .ok_or(Error::Storage)?
            .into_iter()
            .map(|(key, name)| NamedRef {
                id: key.to_string(),
                name,
            })
            .collect();
        items.push(Expense {
            id,
            currency: row.partition,
            rank: row.rank.to_string(),
            total_minor: amount.to_string(),
            units: units.to_string(),
            products,
            acknowledged: acknowledged.unwrap_or(false),
        });
    }
    cmd.commit().await?;
    ctx.json(Report {
        totals,
        items,
        page,
        has_next: ranked.has_next,
    })
}

pub(super) async fn compare(
    counter: &AtomicUsize,
    engine: &str,
    buyer: &mut Client,
    f: &Fixture,
    orders: &[Order],
) -> Result<()> {
    let root = format!("/api/organizations/{}/", f.org);
    let baseline = format!("{root}reference-spending/");
    let report = format!("{root}spending/");
    let mut before = Samples::default();
    let mut after = Samples::default();
    // Only GETs over the unchanged data, reversing the order on each round.
    for round in 0..RUNS {
        let (first, second) = if round % 2 == 0 {
            ((&mut before, &baseline), (&mut after, &report))
        } else {
            ((&mut after, &report), (&mut before, &baseline))
        };
        let a = first.0.request(counter, buyer.get(first.1), 200).await?;
        let b = second.0.request(counter, buyer.get(second.1), 200).await?;
        assert_eq!(a["items"].as_array().unwrap().len(), orders.len());
        assert_eq!(a["has_next"], false);
        assert!(a == b, "spending report changed the public result");
    }
    let single = before.report(engine, "spending_by_order", orders.len());
    let batch = after.report(engine, "spending_batched", orders.len());
    assert!(
        batch > 0 && batch < single,
        "batching did not reduce spending fetches"
    );

    // Add a purchase just above the cheapest tied baskets after timing.
    // Equal totals now span the page boundary, with no missing or repeated ID.
    let extra = buyer.post_json(&format!("{root}orders/"), json!({
        "idempotency_key":"page-boundary", "lines":[{"product_id":f.notebook,"quantity":"1"}]
    })).await?.expect_status(201).json()?;
    let first = buyer.get(&report).await?.expect_status(200).json()?;
    let second = buyer
        .get(&format!("{report}?page=2"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(first["has_next"], true);
    assert_eq!(second["has_next"], false);
    assert_eq!(first["totals"], second["totals"]);
    let head = first["items"].as_array().unwrap();
    let tail = second["items"].as_array().unwrap();
    assert_eq!((head.len(), tail.len()), (20, 1));
    assert_eq!(head[19]["total_minor"], tail[0]["total_minor"]);
    assert_eq!(head[19]["rank"], tail[0]["rank"]);
    let expected: HashSet<_> = orders
        .iter()
        .map(|o| &o.receipt)
        .chain([&extra])
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    let seen: HashSet<_> = head
        .iter()
        .chain(tail)
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(seen, expected);
    Ok(())
}
