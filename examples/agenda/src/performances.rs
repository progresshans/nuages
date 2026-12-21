//! A local program date and a door time are civil values. The opening
//! instant, when confirmed, must include the UTC offset supplied by staff.
use super::{Event, editor};
use nuages::prelude::*;

#[derive(Model)]
#[model(name="agenda.Performance", table="agenda_performance", audit=Required, index(event, day))]
#[schema(fields(id, event, day, doors_at, starts_at, version))]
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
}

impl Policy for Performance {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(editor) {
            Filter::all()
        } else {
            Filter::none()
        }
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

pub(super) fn resource() -> Resource<Performance> {
    let shows = Resource::new()
        .name("agenda.performances")
        .api("/api/performances/")
        .order_by(Performance::DAY.asc());
    #[cfg(feature = "html")]
    let shows = shows.pages("/performances/").admin(
        Admin::at("/admin/performances/")
            .column(Performance::DAY)
            .column(Performance::DOORS_AT)
            .column(Performance::STARTS_AT),
    );
    shows
}
