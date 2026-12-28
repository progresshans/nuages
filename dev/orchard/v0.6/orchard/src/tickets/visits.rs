//! A calendar of days requested at intake. Only open tickets contribute.
use super::{Ticket, TicketQueries};
use nuages::{ReadScope, dto, prelude::*};
use schemars::JsonSchema;
use serde::Serialize;

const VISITS: ResourceHandle<Ticket> = ResourceHandle::new("orchard.visits");
schema!(Visit for Ticket, fields(id, subject, location, status, priority, follow_up), read_only);

#[derive(Serialize, JsonSchema)]
struct Schedule {
    days: Vec<Day>,
    page: u32,
    has_next: bool,
}

#[derive(Serialize, JsonSchema)]
struct Day {
    date: Date,
    #[schemars(with = "dto::PositiveInteger")]
    requests: String,
    #[schemars(with = "dto::NonNegativeInteger")]
    urgent: String,
}

// Use the original caller's scope, page size and account. The grouped SQL
// counts tickets, then pages distinct dates rather than individual tickets.
async fn schedule(tickets: impl ReadScope<Ticket>, page: u32) -> Result<Schedule> {
    let groups = tickets
        .open_repairs()
        .filter_with(|t| t.follow_up.is_not_null())
        .grouped_page_with(page, |t| {
            (
                t.follow_up,
                (t.id.count(), t.id.count().filter(t.priority.eq(1))),
            )
        })
        .await?;
    let mut days = Vec::with_capacity(groups.items.len());
    for (date, (requests, urgent)) in groups.items {
        days.push(Day {
            date: date.ok_or(Error::Internal)?,
            requests: requests.to_string(),
            urgent: urgent.to_string(),
        });
    }
    Ok(Schedule {
        days,
        page: groups.page,
        has_next: groups.has_next,
    })
}

pub(super) fn install(app: App) -> App {
    let visits = VISITS
        .builder()
        .operation_prefix("orchard.visits")
        .read_as::<Visit>()
        .api("/api/repair-visits/")
        .filter_by(Ticket::FOLLOW_UP)
        .order_by(Ticket::ID.desc())
        .admin(
            Admin::at("/admin/repair-visits/")
                .label("Requested visits")
                .read_only()
                .column(Ticket::ID)
                .column(Ticket::SUBJECT)
                .column(Ticket::LOCATION)
                .column(Ticket::FOLLOW_UP)
                .column(Ticket::STATUS)
                .column(Ticket::PRIORITY),
        )
        .admin_page("schedule", "Open visits by day", |view| async move {
            let report = schedule(view.objects(), view.page()?).await?;
            Response::json_attachment("visit-schedule.json", report)
        });
    app.mount(visits).route(
        Route::get_typed(
            "orchard.repair_schedule",
            "/api/repair-schedule/",
            |ctx| async move {
                let mut snapshot = ctx.snapshot().await?;
                let report = schedule(VISITS.read(&mut snapshot)?, ctx.page()?).await?;
                snapshot.commit().await?;
                Ok(report)
            },
        )
        .paged(),
    )
}
