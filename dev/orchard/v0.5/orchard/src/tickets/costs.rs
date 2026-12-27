//! Only the service desk may read the cost register. Leave existing ticket,
//! asset and visit responses unchanged, even for the person who filed them.
use super::Ticket;
use nuages::prelude::*;
use schemars::JsonSchema;
use serde::Serialize;

const COSTS: ResourceHandle<Ticket> = ResourceHandle::new("orchard.costs");
schema!(Register for Ticket, fields(id, subject, status, estimated_cost), read_only);

projection! {
    #[derive(Serialize, JsonSchema)]
    Estimate for Ticket { id, subject, status, estimated_cost }
}

pub(super) fn check_estimate(input: &Values) -> Result<()> {
    // The Decimal field has already validated scale, precision and syntax.
    if input
        .get("estimated_cost")
        .and_then(|v| v.as_str())
        .is_some_and(|v| v.starts_with('-'))
    {
        return Err(Error::field("estimated_cost", "negative_estimate"));
    }
    Ok(())
}

async fn estimates(mut tickets: impl ReadScope<Ticket>, page: u32) -> Result<Page<Estimate>> {
    tickets.page_as::<Estimate>(page).await
}

async fn report(ctx: Context) -> Result<Page<Estimate>> {
    let mut snapshot = ctx.snapshot().await?;
    // This mount has only an admin surface. Its staff check, allowed columns
    // and the caller's current account apply to the transaction as well.
    let rows = estimates(COSTS.read(&mut snapshot)?, ctx.page()?).await?;
    snapshot.commit().await?;
    Ok(rows)
}

pub(super) fn install(app: App) -> App {
    let costs = COSTS
        .builder()
        .read_as::<Register>()
        .order_by(Ticket::ID.desc())
        .page_size(5)
        .admin(
            Admin::at("/admin/repair-costs/")
                .label("Cost estimates (USD)")
                .read_only()
                .column(Ticket::ID)
                .column(Ticket::SUBJECT)
                .column(Ticket::STATUS)
                .column(Ticket::ESTIMATED_COST),
        )
        .admin_page("estimates", "Download estimates", |view| async move {
            let rows = estimates(view.objects(), view.page()?).await?;
            Response::json_attachment("repair-costs.json", rows)
        });
    app.mount(costs)
        .route(Route::get_typed("orchard.repair_costs", "/api/repair-costs/", report).paged())
}
