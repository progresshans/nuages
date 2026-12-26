//! A stock edit and its movement commit together. Existing balances are
//! opening stock, not receipts with a made-up timestamp.
use super::{Product, STOCK, inventory_reader};
use nuages::prelude::*;
use serde_json::{Value, json};

#[derive(Model)]
#[model(
    name = "supply.Movement",
    table = "supply_movement",
    index(product, recorded_at, id)
)]
struct Movement {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    product: Ref<Product>,
    recorded_at: UtcDateTime,
    delta: i64,
    #[column(min = 0)]
    balance: i64,
}

pub(crate) fn register(app: App) -> App {
    app.commands().model::<Movement>().route(
        Route::get(
            "supply.movements",
            "/api/inventory/{id}/movements/",
            schema,
            history,
        )
        .paged(),
    )
}

pub(super) async fn record(mut view: WriteView<Product>) -> Result<Saved<Product>> {
    if view.input().get("on_hand").is_some() {
        let before = view.previous().integer("on_hand")?;
        let balance = view.input().integer("on_hand")?;
        if balance != before {
            let product = Key::<Product>::from_object_id(view.id().ok_or(Error::Internal)?)?;
            let m = Movement::cols();
            // Product stock is non-negative, so this difference fits i64.
            view.insert(vec![
                m.product.set(Ref::new(product)),
                m.recorded_at.set(UtcDateTime::now()?),
                m.delta.set(balance - before),
                m.balance.set(balance),
            ])
            .await?;
        }
    }
    view.save().await
}

fn movements(product: Key<Product>) -> Query<Movement> {
    Movement::filter(|m| m.product.belongs_to(product))
        .asc(|m| m.recorded_at)
        .asc(|m| m.id)
}

async fn history(ctx: Context) -> Result<Response> {
    let product = ctx.path_key::<Product>("id")?;
    let number = ctx.page()?;
    let mut report = ctx.snapshot().await?;
    if !inventory_reader(report.actor()) {
        return Err(Error::Forbidden);
    }
    // Keep the product resource's policy and field mask in the same snapshot.
    let item = report.resource::<Product>(STOCK)?.get(product).await?;
    let on_hand = item["on_hand"].as_str().ok_or(Error::Forbidden)?;
    let m = Movement::cols();
    let entries = movements(product);
    let page = entries
        .project((m.id, m.recorded_at, m.delta, m.balance))
        .window_by(
            m.product,
            (
                m.delta.sum().over(Rows::running()),
                m.delta.avg().over(Rows::preceding(2)),
                m.balance.lag(1),
                m.balance.lead(1),
                Ranking::RowNumber,
            ),
        )
        .page(&mut report, number, 20)
        .await?;
    report.commit().await?;
    let items = page.items.into_iter().map(|row| {
        let (id, time, delta, balance) = row.value;
        let (running, average, previous, next, position) = row.computed;
        let average = average.ok_or(Error::Storage)?;
        Ok(json!({
            "id":id, "recorded_at":time, "position":position.to_string(),
            "delta":delta.to_string(), "balance":balance.to_string(),
            "running_delta":running.ok_or(Error::Storage)?.to_string(),
            "average_delta":{"sum":average.sum_units().to_string(), "count":average.count().to_string()},
            "previous_balance":previous.map(|n| n.to_string()),
            "next_balance":next.map(|n| n.to_string()),
        }))
    }).collect::<Result<Vec<_>>>()?;
    ctx.json(json!({
        "product_id":product, "on_hand":on_hand, "page":page.page,
        "has_next":page.has_next, "items":items,
    }))
}

fn schema() -> Value {
    let number = json!({"type":"string","pattern":"^(0|-?[1-9][0-9]*)$"});
    let quantity = json!({"type":"string","pattern":"^(0|[1-9][0-9]*)$"});
    let key = json!({"type":"string","pattern":"^[1-9][0-9]*$"});
    let adjacent = json!({"anyOf":[quantity,{"type":"null"}]});
    json!({
        "type":"object", "required":["product_id","on_hand","page","has_next","items"],
        "properties":{
            "product_id":key, "on_hand":quantity, "page":{"type":"integer","minimum":1},
            "has_next":{"type":"boolean"},
            "items":{"type":"array","items":{
                "type":"object",
                "required":["id","recorded_at","position","delta","balance","running_delta",
                    "average_delta","previous_balance","next_balance"],
                "properties":{
                    "id":key, "recorded_at":{"type":"string","format":"date-time"}, "position":key,
                    "delta":number, "balance":quantity, "running_delta":number,
                    "average_delta":{"type":"object","required":["sum","count"],
                        "properties":{"sum":number,"count":key}},
                    "previous_balance":adjacent, "next_balance":adjacent
                }
            }}
        }
    })
}
