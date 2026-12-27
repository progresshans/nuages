//! A staff scanner sends one product ID per scan. Return one position
//! per scan, including missing products and repeated scans of one item.
use super::inventory::{Product, STOCK, inventory_reader};
use nuages::prelude::*;
use serde_json::{Value, json};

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
    let mut rows = STOCK.read(&mut report)?.get_many(&ids).await?;
    report.commit().await?;
    for row in rows.iter_mut().flatten() {
        // Keep the scanner's output stable if inventory gains more fields.
        let fields = row.as_object_mut().ok_or(Error::Internal)?;
        fields.retain(|key, _| matches!(key.as_str(), "id" | "sku" | "on_hand"));
        if fields.len() != 3 {
            return Err(Error::Forbidden);
        }
    }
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
