//! A stock edit and its movement commit together. Existing balances are
//! opening stock, not receipts with a made-up timestamp.
use super::{Product, STOCK, inventory_reader};
use nuages::prelude::*;
use serde_json::{Value, json};

#[cfg(all(test, feature = "sqlite"))]
mod volume;

#[derive(Model)]
#[model(
    name = "supply.Movement",
    table = "supply_movement",
    index(product, id)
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
    // The product lock serializes ID allocation for its movements. A clock
    // adjustment may change displayed timestamps, never the balance sequence.
    Movement::filter(|m| m.product.belongs_to(product)).asc(|m| m.id)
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

#[cfg(all(test, feature = "sqlite"))]
#[tokio::test]
async fn stock_order_survives_clock_rollback() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = crate::app().project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let keeper = app.test_user("keeper").await?;
    app.auth()?
        .provision_staff(keeper.id(), "keepers", "supply.manage")
        .await?;
    let mut client = keeper.login().await?;
    client
        .post_json(
            "/api/inventory/",
            json!({
                "sku":"A", "name":"Book", "on_hand":"5", "reorder_at":"1"
            }),
        )
        .await?
        .expect_status(201);
    for (version, balance) in [(1, "12"), (2, "8")] {
        client
            .patch_json(
                "/api/inventory/1/",
                json!({"version":version, "on_hand":balance}),
            )
            .await?
            .expect_status(200);
    }
    // Keep the real edits and simulate a host clock moving back by one day.
    let mut tx = app.transaction().await?;
    let all = Movement::query();
    let keys = tx.keys(&all).await?;
    assert_eq!(keys.len(), 2);
    for (id, time) in keys
        .into_iter()
        .zip(["2024-01-02T00:00:00Z", "2024-01-01T00:00:00Z"])
    {
        tx.update(
            &all,
            id,
            None,
            vec![Movement::RECORDED_AT.set(time.parse()?)],
        )
        .await?;
    }
    tx.commit().await?;
    let result = client
        .get("/api/inventory/1/movements/")
        .await?
        .expect_status(200)
        .json()?;
    let first = &result["items"][0];
    let last = &result["items"][1];
    assert!(first["recorded_at"].as_str().unwrap() > last["recorded_at"].as_str().unwrap());
    assert_eq!(first["running_delta"], "7");
    assert_eq!(first["next_balance"], "8");
    assert_eq!(last["previous_balance"], "12");
    assert_eq!(last["running_delta"], "3");
    assert_eq!(last["balance"], result["on_hand"]);
    app.close().await;
    Ok(())
}
