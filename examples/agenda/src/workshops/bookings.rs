//! A single registration consumes a code, books a seat, records the
//! required audit and queues a notification in the resource transaction.
use super::Workshop;
use nuages::prelude::*;
use sha2::{Digest, Sha256};

#[derive(Model)]
#[model(name = "agenda.Invite", table = "agenda_invite")]
struct Invite {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    workshop: Ref<Workshop>,
    #[column(on_delete = Restrict)]
    recipient: Ref<User>,
    #[column(private, unique, max_len = 64)]
    digest: String,
    #[column(default = false)]
    used: bool,
}

fn digest(code: &str) -> String {
    hex::encode(Sha256::digest(code.as_bytes()))
}

/// Trusted local issuance. Deliver the return value to the named account
/// once. Neither an HTTP endpoint nor an invitation ledger exposes the code.
pub async fn issue_invite(app: &Application, workshop: &str, username: &str) -> Result<String> {
    let workshop = workshop.parse::<Key<Workshop>>()?;
    let recipient = app
        .auth()?
        .find_user(username)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let code = UuidKey::<()>::new_v4()?.to_string();
    let mut tx = app.transaction().await?;
    tx.insert(vec![
        Invite::WORKSHOP.set(Ref::new(workshop)),
        Invite::RECIPIENT.set(Ref::new(recipient)),
        Invite::DIGEST.set(digest(&code)),
    ])
    .await?;
    tx.commit().await?;
    Ok(code)
}

#[derive(Model)]
#[model(name = "agenda.Booking", table = "agenda_booking", audit = Required,
        unique(workshop, attendee), unique(workshop, seat))]
#[schema(fields(id, workshop(create_only), badge_name(create_only), seat, version))]
struct Booking {
    id: Key<Self>,
    #[column(on_delete = Restrict, from_actor)]
    attendee: Ref<User>,
    #[column(on_delete = Restrict, label = "워크숍 ID")]
    workshop: Ref<Workshop>,
    #[column(label = "명찰 이름", max_len = 48)]
    badge_name: String,
    #[column(label = "좌석 번호", min = 1)]
    seat: i64,
    version: Revision,
}

impl Policy for Booking {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        match actor.and_then(Actor::key_for::<User>) {
            Some(user) => Self::ATTENDEE.belongs_to(user),
            None => Filter::none(),
        }
    }
    fn can_create(actor: &Actor) -> bool {
        actor.key_for::<User>().is_some()
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        action == Action::Edit && actor.key_for() == Some(self.attendee.id())
    }
}

#[derive(Model)]
#[model(
    name = "agenda.SeatChange",
    table = "agenda_seat_change",
    unique(booking, prior_version)
)]
struct SeatChange {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    booking: Ref<Booking>,
    #[column(min = 1)]
    prior_version: i64,
    #[column(private, max_len = 160)]
    reason: String,
}

async fn claim(mut view: WriteView<Booking>) -> Result<Saved<Booking>> {
    let user = view.actor().key_for::<User>().ok_or(Error::Forbidden)?;
    let workshop = view.input().text("workshop")?.parse::<Key<Workshop>>()?;
    let code = digest(view.input().text("invite")?);
    let unused = QuerySet::new(
        Invite::DIGEST
            .eq(code)
            .and(Invite::RECIPIENT.belongs_to(user))
            .and(Invite::WORKSHOP.belongs_to(workshop))
            .and(Invite::USED.eq(false)),
    );
    if view
        .update_where(&unused, vec![Invite::USED.set(true)])
        .await?
        != 1
    {
        return Err(Error::field("invite", "invalid_value"));
    }
    view.save().await
}

async fn move_seat(mut view: WriteView<Booking>) -> Result<Saved<Booking>> {
    let booking = Key::<Booking>::from_object_id(view.id().ok_or(Error::Internal)?)?;
    let version = view.expected().ok_or(Error::Internal)?;
    let reason = view.input().text("reason")?.to_owned();
    // This private note must also roll back if another attendee has the seat.
    view.insert(vec![
        SeatChange::BOOKING.set(Ref::new(booking)),
        SeatChange::PRIOR_VERSION.set(version.get()),
        SeatChange::REASON.set(reason),
    ])
    .await?;
    view.save().await
}

pub(super) fn register(app: App) -> App {
    let schema = Schema::new()
        .field(
            Booking::BADGE_NAME,
            FieldOptions::new().alias("name").trim(),
        )
        .field(Booking::SEAT, FieldOptions::new().required_on_update())
        .create_inputs(
            Form::new().field(
                Input::text("invite")
                    .label("초대 코드")
                    .secret()
                    .required()
                    .max_len(36),
            ),
        )
        .update_inputs(
            Form::new().field(
                Input::text("reason")
                    .label("좌석 변경 사유")
                    .trim()
                    .required()
                    .max_len(160),
            ),
        );
    let bookings = Resource::<Booking>::new()
        .name("agenda.bookings")
        .api("/api/bookings/")
        .with_schema(schema)
        .on_create(claim)
        .on_update(move_seat)
        .notify_on_create();
    #[cfg(feature = "html")]
    let bookings = bookings.pages("/bookings/");
    app.model::<Invite>().model::<SeatChange>().mount(bookings)
}
