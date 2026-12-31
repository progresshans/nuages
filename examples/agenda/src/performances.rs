//! A local program date and a door time are civil values. The opening
//! instant, when confirmed, must include the UTC offset supplied by staff.
use super::{Event, editor, editor_scope};
use nuages::prelude::*;

#[derive(Model)]
#[model(name="agenda.Performance", table="agenda_performance", audit=Required, index(event, day))]
#[schema(fields(id, event, day, doors_at, starts_at, fee_usd, seating, version))]
pub struct Performance {
    pub id: Key<Self>,
    #[column(label="행사 ID", on_delete=Restrict)]
    pub event: Ref<Event>,
    #[column(label = "공연일")]
    pub day: Date,
    #[column(label = "입장 시각 (현지)")]
    pub doors_at: LocalTime,
    #[column(label = "시작 일시 (UTC 오프셋 포함)")]
    pub starts_at: Option<UtcDateTime>,
    pub version: Revision,
    /// A signed charge or credit per ticket, always denominated in USD.
    #[column(label = "티켓당 요금 조정 (USD)")]
    pub fee_usd: Option<Decimal<18, 2>>,
    #[column(label = "좌석 배치 (JSON)")]
    pub seating: Option<JsonDocument>,
}

#[cfg(feature = "html")]
projection! {
    #[projection(read, dto)]
    Schedule for Performance { day, doors_at, starts_at, fee_usd }
}

// List pages do not need the full seating document. It remains editable
// and appears in detail, create, update and administrator responses.
schema!(PerformanceCard for Performance, fields(id, event, day, doors_at, starts_at, fee_usd, version), read_only);

impl Policy for Performance {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        editor_scope(actor)
    }
    fn can_create(actor: &Actor) -> bool {
        editor(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        editor(actor) && matches!(action, Action::Edit | Action::Delete)
    }
    fn can_admin(actor: &Actor) -> bool {
        editor(actor)
    }
}

// The program's printed day and a viewer's local day can differ. A show
// without a confirmed instant does not belong in this time-based listing.
async fn by_local_day(view: ListView<Performance>) -> Result<Response> {
    let day = view.query::<Date>("day")?.ok_or(Error::Invalid("day"))?;
    let zone = view
        .query::<&str>("time_zone")?
        .ok_or(Error::Invalid("time_zone"))?;
    let shows = view
        .objects()
        .filter_expr(Performance::STARTS_AT.in_local_day(day, zone)?)
        .order_by(|p| p.starts_at.asc());
    view.json(shows.page(view.page()?).await?)
}

pub(super) fn resource() -> Resource<Performance> {
    let shows = Resource::new()
        .name("agenda.performances")
        .api("/api/performances/")
        .list_as::<PerformanceCard>()
        .view(
            Route::list(
                "agenda.performance_day",
                "/api/performances/day/",
                by_local_day,
            )
            .query(QueryParam::text("day").required())
            .query(QueryParam::text("time_zone").required()),
        )
        .order_by(|row| row.day.asc());
    #[cfg(feature = "html")]
    let shows = shows
        .pages("/performances/")
        .admin(
            Admin::at("/admin/performances/")
                .columns::<Schedule>()
                .add_fields(|inputs| {
                    inputs
                        .field_order(Performance::EVENT)
                        .fieldset("일정과 요금", Schedule::columns())
                }),
        )
        .admin_page("schedule", "일정 내려받기", |view| async move {
            let page = view
                .objects()
                .select::<Schedule>()
                .page(view.page()?)
                .await?;
            Response::json_attachment("schedule.json", page)
        });
    shows
}
