//! The list, nested parent key and child staff scope each constrain
//! ranking. Hidden records must not change counts or later pages.
use super::{sign_in, start};
use nuages::{data::measure_queries, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name = "rank.Venue", table="rank_venue", audit=Required)]
#[schema(fields(id, title, version))]
struct Venue {
    id: Key<Self>,
    title: String,
    version: Revision,
}

schema!(VenueCard for Venue, fields(id, title), read_only);

impl Policy for Venue {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn can_create(actor: &Actor) -> bool {
        actor.can("clinic.edit")
    }
}

#[derive(Model)]
#[model(name="rank.Booking",table="rank_booking",audit=Required)]
#[schema(fields(id, venue, active, listed, protected, version))]
struct Booking {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    venue: Ref<Venue>,
    active: bool,
    listed: bool,
    protected: bool,
    version: Revision,
}

impl Policy for Booking {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        actor.can("clinic.edit")
    }
    fn can_admin(actor: &Actor) -> bool {
        actor.can("clinic.edit")
    }
    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.deny_aggregate(Self::PROTECTED);
        fields
    }
}

const BOOKINGS: ResourceHandle<Booking> = ResourceHandle::new("rank.bookings");

async fn report(view: ListView<Venue>) -> Result<Response> {
    let score = BOOKINGS.count_by(Booking::VENUE).filter(|b| b.active);
    let parents = view.objects().filter(|v| v.title.ne("Outside"));
    let (rows, stats) =
        measure_queries(parents.rank_by_count(score, |v| v.title, view.page()?)).await;
    let rows = rows?;
    assert_eq!(stats.statements, 1);
    view.json(rows)
}

fn app() -> App {
    let venues = Resource::<Venue>::new()
        .name("rank.venues")
        .api("/venues/")
        .admin(Admin::at("/office/").column(Venue::ID).column(Venue::TITLE))
        .page_size(2)
        .admin_page("list", "Activity", report)
        .admin_page("forbidden", "Private", |view| async move {
            let score = BOOKINGS.count_by(Booking::VENUE).filter(|b| b.protected);
            view.json(view.objects().rank_by_count(score, |v| v.title, 1).await?)
        })
        .admin_page("hidden", "Hidden", |view| async move {
            let score = BOOKINGS.count_by(Booking::VENUE);
            view.json(
                view.objects()
                    .rank_by_count(score, |v| v.version, 1)
                    .await?,
            )
        })
        .view(Route::list("rank.outside", "/outside/", report));
    let writer = Resource::<Booking>::new()
        .name("rank.writer")
        .nested(
            Booking::VENUE,
            Resource::<Venue>::new().read_as::<VenueCard>(),
        )
        .api("/bookings/");
    let staff = BOOKINGS
        .builder()
        .read_only()
        .narrow(|_| Booking::LISTED.eq(true))
        .nested(
            Booking::VENUE,
            Resource::<Venue>::new()
                .read_as::<VenueCard>()
                .narrow(|_| Venue::TITLE.ne("Sealed")),
        )
        .admin(
            Admin::at("/desk/")
                .column(Booking::VENUE)
                .column(Booking::ACTIVE)
                .column(Booking::PROTECTED),
        );
    App::new("Reports").mount(venues).mount(writer).mount(staff)
}

#[tokio::test]
async fn ranking_checks_the_parent_both_child_scopes_and_every_metric_input() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = start(root.path(), app()).await?;
    let mut staff = sign_in(&app, "reviewer", true).await?;
    let mut observer = sign_in(&app, "reader", false).await?;
    for title in ["Sealed", "Empty", "West", "East", "Outside"] {
        staff
            .post_json("/venues/", json!({"title":title}))
            .await?
            .expect_status(201);
    }
    for (venue, active, listed) in [
        ("1", true, true),
        ("3", true, true),
        ("3", false, true),
        ("3", true, false),
        ("4", true, true),
        ("4", true, true),
        ("5", true, true),
    ] {
        staff
            .post_json(
                "/bookings/",
                json!({
                    "venue_id":venue, "listed":listed,"active":active,"protected":false
                }),
            )
            .await?
            .expect_status(201);
    }
    observer.get("/office/").await?.expect_status(200);
    observer
        .get("/office/pages/list/")
        .await?
        .expect_status(403);
    for denied in [
        "/outside/",
        "/office/pages/forbidden/",
        "/office/pages/hidden/",
    ] {
        staff.get(denied).await?.expect_status(403);
    }
    let first = staff
        .get("/office/pages/list/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        first,
        json!({"items":[["East",2],["West",1]],"page":1,"has_next":true})
    );
    let last = staff
        .get("/office/pages/list/?page=2")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        last,
        json!({"items":[["Sealed",0],["Empty",0]],"page":2,"has_next":false})
    );
    app.close().await;
    Ok(())
}
