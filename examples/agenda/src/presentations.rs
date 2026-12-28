//! Evaluate submissions before the event. Admission inventory and badge
//! check-in belong to the separate Talk service.
use super::{Event, editor, schedule_staff};
use nuages::prelude::*;

const APPROVE: Action = Action::named("agenda.approve");
const REJECT: Action = Action::named("agenda.reject");

#[derive(Model)]
#[model(name = "agenda.Presentation", table = "agenda_presentation", audit = Required)]
#[schema(fields(id, event(create_only), title, speaker, status(read_only), version))]
pub struct Presentation {
    pub id: Key<Self>,
    #[column(label = "행사", on_delete = Restrict)]
    pub event: Ref<Event>,
    #[column(label = "발표 제목", max_len = 120)]
    pub title: String,
    #[column(label = "발표자", max_len = 80)]
    pub speaker: String,
    #[column(label = "심사 상태", max_len = 16, default = "pending")]
    pub status: String,
    pub version: Revision,
}

impl Policy for Presentation {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(schedule_staff) {
            Filter::all()
        } else {
            Filter::none()
        }
    }
    fn can_admin(actor: &Actor) -> bool {
        schedule_staff(actor)
    }
    fn can_view_history(&self, actor: &Actor) -> bool {
        schedule_staff(actor)
    }
    fn can_manage(actor: &Actor) -> bool {
        editor(actor)
    }
    fn can_create(actor: &Actor) -> bool {
        editor(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        editor(actor)
            && self.status == "pending"
            && matches!(action, Action::Edit | Action::Delete | APPROVE | REJECT)
    }
}

schema!(Picker for Event, fields(id, title), read_only);

// A declined event retains its historical submissions, but does not
// accept new ones. This rule also runs for the event's inline form.
fn accepting(actor: &Actor) -> Filter<Event> {
    if editor(actor) {
        Event::APPROVED.is_null() | Event::APPROVED.eq(Some(true))
    } else {
        Filter::none()
    }
}

#[cfg(feature = "translations")]
pub(super) fn english() -> nuages::Locale {
    nuages::Locale::new("en", "English")
        .message("admin.agenda.events", "Events")
        .message("admin.agenda.presentations", "Presentation proposals")
        .message("field.agenda.events.title", "Event title")
        .message("field.agenda.events.track", "Track code")
        .message("field.agenda.events.room", "Room")
        .message("field.agenda.events.seats", "Seats")
        .message("field.agenda.events.note", "Internal note")
        .message("field.agenda.events.approved", "Approved")
        .message("field.agenda.presentations.title", "Presentation title")
        .message("field.agenda.presentations.speaker", "Speaker")
        .message("field.agenda.presentations.event", "Event")
        .message("field.agenda.presentations.status", "Review status")
        .message(
            "error.agenda.events.title.too_long",
            "Use a shorter event title.",
        )
        .message(
            "error.agenda.presentations.title.too_long",
            "Use a shorter presentation title.",
        )
        .message(
            "error.agenda.presentations.speaker.too_long",
            "Use a shorter speaker name.",
        )
}

pub(super) fn resource() -> Resource<Presentation> {
    let submissions = Resource::new()
        .name("agenda.presentations")
        .api("/api/presentations/")
        .relation_for(
            Presentation::EVENT,
            Resource::<Event>::new().read_as::<Picker>(),
            Event::TITLE,
            accepting,
        )
        .search(Presentation::TITLE)
        .action(APPROVE, "approve", |_| {
            Ok(vec![Presentation::STATUS.set("approved".into())])
        })
        .action(REJECT, "reject", |_| {
            Ok(vec![Presentation::STATUS.set("rejected".into())])
        })
        .notify(APPROVE);
    #[cfg(feature = "html")]
    let submissions = submissions
        .pages("/presentations/")
        .admin(
            Admin::at("/admin/presentations/")
                .label("발표 신청")
                .column(Presentation::TITLE)
                .column(Presentation::SPEAKER)
                .column(Presentation::EVENT)
                .column(Presentation::STATUS)
                .search(Presentation::TITLE)
                .search(Presentation::SPEAKER)
                .filter_by(Presentation::STATUS)
                .sortable(Presentation::TITLE)
                .history()
                .action(APPROVE)
                .bulk_action(APPROVE)
                .action_label_for(APPROVE, "승인")
                .action(REJECT)
                .atomic_bulk_action(REJECT)
                .action_label_for(REJECT, "반려"),
        )
        .admin_list_page_for("review", "발표 심사", schedule_staff, "agenda/review.html");
    submissions
}
