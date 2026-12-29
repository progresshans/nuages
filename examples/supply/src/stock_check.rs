//! A staff scanner sends one product ID per scan. Return one position
//! per scan, including missing products and repeated scans of one item.
use super::inventory::{Product, STOCK, inventory_reader};
use nuages::prelude::*;
use serde_json::{Value, json};

// Preserve the scanner's public wire format independently of new inventory columns.
projection! {
    #[derive(serde::Serialize)]
    Scan for Product { id, sku, #[from_query(display)] on_hand }
}

pub(super) fn route() -> Route {
    Route::get("supply.stock_check", "/api/stock-check/", schema, check)
        .query(QueryParam::text("id").required().repeated())
}

async fn check(ctx: Context) -> Result<Response> {
    let ids = ctx
        .query::<Vec<Key<Product>>>("id")?
        .ok_or(Error::Invalid("id"))?;
    let mut report = ctx.snapshot().await?;
    if !inventory_reader(report.actor()) {
        return Err(Error::Forbidden);
    }
    let rows = STOCK
        .read(&mut report)?
        .select::<Scan>()
        .get_many(&ids)
        .await?;
    report.commit().await?;
    ctx.json(json!({"items":rows}))
}

fn schema() -> Value {
    let item = json!({
        "type":"object", "additionalProperties":false,
        "required":["id","sku","on_hand"],
        "properties":{
            "id":{"type":"string","pattern":"^[1-9][0-9]*$"},
            "sku":{"type":"string"},
            "on_hand":{"type":"string","pattern":"^[0-9]+$"}
        }
    });
    json!({"type":"object", "additionalProperties":false, "required":["items"],
        "properties":{"items":{"type":"array","items":{"anyOf":[item,{"type":"null"}]}}}})
}
