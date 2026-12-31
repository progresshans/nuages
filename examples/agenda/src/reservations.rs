//! Staff hold one seat per performance. A named ticket can be prepared
//! before confirmation, which fixes the booking and queues one notice.
use super::{Performance, editor, editor_scope};
use nuages::prelude::*;

pub(super) const CONFIRM: Action = Action::named("agenda.confirm");

#[derive(Model)]
#[model(name="agenda.Reservation",table="agenda_reservation",audit=Required,unique(performance,seat))]
#[schema(fields(
    id,
    seat,
    performance(create_only),
    pickup_day,
    pickup_at,
    pickup_desk,
    booked_at(create_only),
    price_usd,
    preferences,
    confirmed(read_only),
    version
))]
pub struct Reservation {
    pub id: UuidKey<Self>,
    #[column(label = "좌석 코드", max_len = 32)]
    pub seat: String,
    #[column(label="공연 ID", on_delete=Restrict)]
    pub performance: Ref<Performance>,
    #[column(label = "티켓 수령일")]
    pub pickup_day: Date,
    #[column(label = "티켓 수령 시각 (현지)")]
    pub pickup_at: LocalTime,
    #[column(label = "예약 일시 (UTC 오프셋 포함)")]
    pub booked_at: UtcDateTime,
    #[column(label = "티켓 금액 (USD)")]
    pub price_usd: Decimal<18, 2>,
    #[column(label = "수령 요청 사항 (JSON)")]
    pub preferences: Option<JsonDocument>,
    #[column(label = "예약 확정", default = false)]
    pub confirmed: bool,
    pub version: Revision,
    #[column(label = "티켓 수령 창구", max_len = 100)]
    pub pickup_desk: Option<String>,
    #[cfg(feature = "delivery")]
    #[file(max_count = 3, max_bytes = 64 * 1024,
        label = "수령 안내 · 확정 메일에 첨부할 UTF-8 텍스트",
        read = |_, actor| actor.is_some_and(editor), validate_reader = super::delivery::instruction)]
    pub instructions: File<Self>,
    #[cfg(feature = "delivery")]
    #[file(max_count = 2, max_bytes = 256 * 1024, label = "내부 기록 · 메일에서 제외",
        read = |_, actor| actor.is_some_and(editor))]
    pub records: File<Self>,
}

impl Policy for Reservation {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        editor_scope(actor)
    }
    fn can_create(actor: &Actor) -> bool {
        editor(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        editor(actor)
            && !self.confirmed
            && matches!(action, Action::Edit | Action::Delete | CONFIRM)
    }
    fn can_admin(actor: &Actor) -> bool {
        editor(actor)
    }
}

#[derive(Model)]
#[model(name="agenda.Ticket",table="agenda_ticket",audit=Required)]
#[schema(fields(id, holder, reservation(create_only), version))]
pub struct Ticket {
    pub id: UuidKey<Self>,
    #[column(label = "수령인")]
    pub holder: String,
    #[column(label="예약 UUID",unique,on_delete=Restrict)]
    pub reservation: UuidRef<Reservation>,
    pub version: Revision,
}

impl Policy for Ticket {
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

pub(super) fn resource() -> Resource<Reservation> {
    let bookings = Resource::new()
        .name("agenda.reservations")
        .api("/api/reservations/")
        .filter_by(Reservation::CONFIRMED)
        .search(Reservation::SEAT)
        .order_by(|row| row.booked_at)
        .action(CONFIRM, "confirm", |_| {
            Ok(vec![Reservation::CONFIRMED.set(true)])
        })
        .notify(CONFIRM);
    #[cfg(feature = "html")]
    let bookings = bookings.pages("/reservations/").admin(
        Admin::at("/admin/reservations/")
            .column(Reservation::SEAT)
            .column(Reservation::PERFORMANCE)
            .column(Reservation::PICKUP_DAY)
            .column(Reservation::PICKUP_DESK)
            .column(Reservation::BOOKED_AT)
            .column(Reservation::PRICE_USD)
            .column(Reservation::CONFIRMED)
            .action(CONFIRM)
            .bulk_action(CONFIRM)
            .action_label_for(CONFIRM, "예약 확정"),
    );
    bookings
}

pub(super) fn tickets() -> Resource<Ticket> {
    let tickets = Resource::new()
        .name("agenda.tickets")
        .api("/api/tickets/")
        .search(Ticket::HOLDER);
    #[cfg(feature = "html")]
    let tickets = tickets.pages("/tickets/").admin(
        Admin::at("/admin/tickets/")
            .column(Ticket::HOLDER)
            .column(Ticket::RESERVATION),
    );
    tickets
}
