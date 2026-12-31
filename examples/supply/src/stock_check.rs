//! A staff scanner sends one product ID per scan. Return one position
//! per scan, including missing products and repeated scans of one item.
use super::inventory::{Product, STOCK, Sku, inventory_reader};
use nuages::{dto, prelude::*};
use schemars::JsonSchema;
use serde::Serialize;

// Preserve the scanner's public wire format independently of new inventory columns.
#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Scan {
    #[schemars(with = "dto::PositiveInteger")]
    id: Key<Product>,
    #[schemars(with = "String")]
    sku: Sku,
    #[schemars(regex(pattern = "^[0-9]+$"))]
    on_hand: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ScanResult {
    items: Vec<Option<Scan>>,
}

pub(super) fn route() -> Route {
    Route::get_typed("supply.stock_check", "/api/stock-check/", check)
        .query(QueryParam::key::<Product>("id").required().repeated())
}

async fn check(ctx: Context) -> Result<ScanResult> {
    let ids = ctx
        .query::<Vec<Key<Product>>>("id")?
        .ok_or(Error::Invalid("id"))?;
    let mut report = ctx.snapshot().await?;
    if !inventory_reader(report.actor()) {
        return Err(Error::Forbidden);
    }
    let rows = STOCK
        .read(&mut report)?
        .values(|p| (p.id, p.sku, p.on_hand))
        .get(ids)
        .await?;
    report.commit().await?;
    let items = rows
        .into_iter()
        .map(|row| {
            row.map(|(id, sku, on_hand)| Scan {
                id,
                sku,
                on_hand: on_hand.to_string(),
            })
        })
        .collect();
    Ok(ScanResult { items })
}
