//! Optional PostgreSQL venue directory. Search the stored collection and
//! booking windows on the server before applying the ordinary page size.
use super::{editor, schedule_staff};
use nuages::prelude::*;

#[derive(Model)]
#[model(name="agenda.Venue",table="agenda_venue",audit=Required)]
#[schema(fields(id, name, amenities, open_days, group_size, version))]
pub struct Venue {
    id: Key<Self>,
    #[column(max_len = 100)]
    name: String,
    amenities: PgArray<String>,
    open_days: PgRange<Date>,
    group_size: PgRange<i32>,
    version: Revision,
}

impl Policy for Venue {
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
    fn can_manage(actor: &Actor) -> bool {
        editor(actor)
    }
    fn can_create(actor: &Actor) -> bool {
        editor(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        editor(actor) && matches!(action, Action::Edit | Action::Delete)
    }
    fn can_view_history(&self, actor: &Actor) -> bool {
        schedule_staff(actor)
    }
}

async fn available(view: ListView<Venue>) -> Result<Response> {
    let day = view.query::<Date>("day")?.ok_or(Error::Invalid("day"))?;
    let count = view
        .query::<i64>("people")?
        .and_then(|x| i32::try_from(x).ok())
        .filter(|&n| n > 0)
        .ok_or(Error::Invalid("people"))?;
    let amenity = view
        .query::<&str>("amenity")?
        .filter(|a| !a.is_empty())
        .ok_or(Error::Invalid("amenity"))?;
    let rooms = view.objects().filter(|v| {
        v.open_days.contains(day) & v.group_size.contains(count) & v.amenities.contains(amenity)
    });
    view.json(rooms.page(view.page()?).await?)
}

/// Install only on a PostgreSQL instance of Agenda.
pub fn register(app: App) -> App {
    let venues = Resource::<Venue>::new()
        .name("agenda.venues")
        .default_api()
        .order_by(|v| v.name.asc())
        .view(
            Route::list("agenda.venue_search", "/api/venues/available/", available)
                .query(QueryParam::text("day").required())
                .query(QueryParam::integer("people").required())
                .query(QueryParam::text("amenity").required()),
        );
    #[cfg(feature = "html")]
    let venues = venues.admin(
        Admin::default()
            .history()
            .column(Venue::NAME)
            .column(Venue::AMENITIES),
    );
    app.mount(venues)
}
