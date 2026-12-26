//! An application upgrade on the current framework. The original writer
//! commits an actual resource action before the upgraded worker starts.
use super::{RECIPIENT, attach, check_mail, confirm, login, reserve, setup};
use agenda::{Event, Performance};
use nuages::{
    mail::Mailer,
    prelude::*,
    tasks::{Outcome, Retry, State, Task, TaskKey},
};
use serde_json::Value;
use std::time::Duration;

#[derive(Model)]
#[model(name="agenda.Reservation",table="agenda_reservation",audit=Required,unique(performance,seat))]
#[schema(fields(
    id,
    seat,
    performance(create_only),
    pickup_day,
    pickup_at,
    booked_at(create_only),
    price_usd,
    preferences,
    confirmed(read_only),
    version
))]
struct OriginalReservation {
    id: UuidKey<Self>,
    #[column(max_len = 32)]
    seat: String,
    #[column(on_delete = Restrict)]
    performance: Ref<Performance>,
    pickup_day: Date,
    pickup_at: LocalTime,
    booked_at: UtcDateTime,
    price_usd: Decimal<18, 2>,
    preferences: Option<JsonDocument>,
    #[column(default = false)]
    confirmed: bool,
    version: Revision,
}

const CONFIRM: Action = Action::named("agenda.confirm");

fn manages(actor: &Actor) -> bool {
    actor.is_staff() && actor.can("agenda.manage")
}

impl Policy for OriginalReservation {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(manages) {
            Filter::all()
        } else {
            Filter::none()
        }
    }
    fn can_create(actor: &Actor) -> bool {
        manages(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        manages(actor) && !self.confirmed && matches!(action, Action::Edit | CONFIRM)
    }
}

fn previous() -> App {
    let key = TaskKey::new("agenda.confirmation", 1);
    let retry = Retry::new(4, Duration::from_secs(10), Duration::from_secs(30));
    let mut bookings = Resource::<OriginalReservation>::new()
        .name("agenda.reservations")
        .api("/api/reservations/")
        .action(CONFIRM, "confirm", |_| {
            Ok(vec![OriginalReservation::CONFIRMED.set(true)])
        })
        .notify(CONFIRM)
        .enqueue(CONFIRM, key);
    for (slot, count) in [("instructions", 3), ("records", 2)] {
        bookings = bookings.attachment(Attachment::new(slot, count, 64 * 1024, |_, actor| {
            actor.is_some_and(manages)
        }));
    }
    App::new("Agenda")
        .accounts(Accounts::username().signup().password_confirmation())
        // Producer only. Never use this handler to send a message.
        .task(Task::external(key, retry, |_| async { Outcome::Stop }))
        .mount(
            Resource::<Event>::new()
                .name("agenda.events")
                .api("/api/events/"),
        )
        .mount(
            Resource::<Performance>::new()
                .name("agenda.performances")
                .api("/api/performances/"),
        )
        .mount(bookings)
}

#[tokio::test]
async fn queued_confirmation_keeps_its_booking_and_documents_across_upgrade() -> Result<()> {
    let mut site = setup(previous()).await?;
    let id = reserve(&mut site, None).await?;
    attach(&mut site, id).await?;
    let receipt = confirm(&mut site, id).await?;
    let task = site.app.tasks().get(&receipt).await?;
    let path = format!("/api/reservations/{id}/");
    let before = site.editor.get(&path).await?.expect_status(200).json()?;
    assert!(before.get("pickup_desk").is_none());
    site.app.close().await;

    let mailer = Mailer::local();
    let upgraded = agenda::app_with_mailer(mailer.clone()).project(site.root.path())?;
    assert!(upgraded.migrations().make()?.is_some());
    upgraded.migration_command("apply").await?;
    assert!(upgraded.migrations().make()?.is_none());
    let app = upgraded.start().await?;
    let mut editor = login(&app, "confirmer", &site.password).await?;
    let mut after = editor.get(&path).await?.expect_status(200).json()?;
    assert_eq!(
        after.as_object_mut().unwrap().remove("pickup_desk"),
        Some(Value::Null)
    );
    assert_eq!(after, before);
    let audit = app.audit_key("agenda.reservations", id).await?;
    assert_eq!(audit.len(), 3);
    let queued = app.tasks().get(&receipt).await?;
    assert_eq!(queued.state, State::Queued);
    assert_eq!(queued.name, "agenda.confirmation");
    assert_eq!(queued.version, 1);
    assert_eq!(queued.attempts, 0);
    assert_eq!(queued.created_at, task.created_at);
    assert_eq!(queued.input, task.input);
    assert_eq!(queued.request_id, task.request_id);
    assert_eq!(queued.request_id.as_ref(), Some(&audit[2].request_id));
    assert!(app.tasks().run_one().await?);
    let message = mailer.take().unwrap();
    assert!(!message.text().contains("수령 창구"));
    check_mail(message, id, &receipt, RECIPIENT);
    app.close().await;

    upgraded.migration_command("apply").await?;
    let reopened = upgraded.start().await?;
    assert_eq!(reopened.tasks().get(&receipt).await?.state, State::Done);
    assert!(!reopened.tasks().run_one().await?);
    assert!(mailer.take().is_none());
    let notices = reopened.jobs().unwrap();
    assert!(notices.deliver_one().await?);
    assert!(!notices.deliver_one().await?);
    let sent = notices.notifications().await?;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].object_id, id.to_string());
    reopened.close().await;
    Ok(())
}
