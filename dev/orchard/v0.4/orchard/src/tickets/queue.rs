//! The current account's ticket scope applies to both totals and rows.
use super::{ASSETS, Ticket};
use nuages::{ReadScope, prelude::*};
use serde_json::{Value, json};

pub(super) fn route() -> Route {
    Route::get(
        "orchard.repair_summary",
        "/api/repair-summary/",
        schema,
        summary,
    )
}

async fn summary(ctx: Context) -> Result<Response> {
    let mut snapshot = ctx.snapshot().await?;
    let report = queue_totals(ASSETS.read(&mut snapshot)?).await?;
    snapshot.commit().await?;
    ctx.json(report)
}

pub(super) async fn download(view: ListView<Ticket>) -> Result<Response> {
    Response::json_attachment("repair-queue.json", queue_totals(view.objects()).await?)
}

async fn queue_totals(tickets: impl ReadScope<Ticket>) -> Result<Value> {
    let t = Ticket::cols();
    let groups = tickets
        .group_by((t.status, t.priority))
        .annotate((t.id.count(), t.asset_tag.count()))
        .all()
        .await?
        .into_iter()
        .map(|((status, priority), (count, tagged))| {
            json!({"status": status, "priority": priority.to_string(),
            "count": count.to_string(), "tagged": tagged.to_string()})
        })
        .collect::<Vec<_>>();
    Ok(json!({"groups":groups}))
}

fn schema() -> Value {
    let number = json!({"type":"string", "pattern":"^[0-9]+$"});
    let item = json!({
        "type":"object", "additionalProperties":false,
        "required":["status","priority","count","tagged"],
        "properties":{
            "status":{"type":"string"},
            "priority":number, "count":number, "tagged":number
        }
    });
    json!({"type":"object", "additionalProperties":false, "required":["groups"],
        "properties":{"groups":{"type":"array","items":item}}})
}
