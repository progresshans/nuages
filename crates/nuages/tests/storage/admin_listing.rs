//! Exercise admin-only input through real organization routes. A hidden
//! value must not affect a search result, page boundary or sort position.
use super::{Member, Office, manager};
use nuages::{Client, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name = "district.Session", table = "district_session", scope = office)]
#[schema(fields(
    id,
    title,
    room,
    approved,
    seats,
    day,
    fee,
    live,
    host(fields(username)),
    data,
    version
))]
struct Session {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    office: UuidRef<Office>,
    title: String,
    room: Option<String>,
    approved: Option<bool>,
    seats: Option<i64>,
    day: Date,
    fee: Decimal<18, 2>,
    #[column(default = false)]
    live: bool,
    #[column(on_delete = Restrict, from_actor)]
    host: Ref<User>,
    data: Option<JsonDocument>,
    #[column(private)]
    internal: Option<String>,
    version: Revision,
}

impl Policy for Session {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(a: &Actor) -> bool {
        a.is_staff()
    }
    fn can_create(a: &Actor) -> bool {
        manager(a)
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(manager) {
            fields.hide(Self::ROOM);
            fields.hide(Self::SEATS);
        }
        fields
    }
    fn restrict(&self, _: Option<&Actor>, fields: &mut FieldAccess<Self>) {
        if self.title.starts_with("Locked") {
            fields.hide(Self::ROOM);
            fields.hide(Self::SEATS);
        }
    }
}

const API: &str = "/api/places/{org}/sessions/";
const ADMIN: &str = "/review/{org}/sessions/";

fn sessions() -> Resource<Session> {
    Resource::new()
        .name("district.sessions")
        .membership(Session::OFFICE, Member::USER, Member::ACTIVE, |m| {
            Some(if m.manager { "manager" } else { "reader" })
        })
        .api(API)
        .page_size(1)
        .search(Session::TITLE)
        .filter_by(Session::LIVE)
        .order_by(Session::ID.asc())
        .with_schema(
            Schema::new()
                .field(
                    Session::ROOM,
                    FieldOptions::new().alias("venue").label("Location"),
                )
                .field(Session::SEATS, FieldOptions::new().alias("capacity")),
        )
}

pub(super) fn register(app: App) -> App {
    let desk = Admin::at(ADMIN)
        .column(Session::TITLE)
        .column(Session::ROOM)
        .column(Session::SEATS)
        .search(Session::TITLE)
        .search(Session::ROOM)
        .filter(Session::APPROVED)
        .filter(Session::DAY)
        .filter(Session::FEE)
        .filter(Session::ROOM)
        .filter(Session::SEATS)
        .sortable(Session::TITLE)
        .sortable(Session::SEATS)
        .sortable(Session::ROOM);
    app.mount(sessions().admin(desk))
}

#[test]
fn invalid_admin_controls_fail_at_registration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = || App::new("Schedule").accounts(Accounts::username());
    register(site()).project(root.path())?;
    for invalid in [
        Admin::at(ADMIN).search(Session::ROOM).search(Session::ROOM),
        Admin::at(ADMIN).filter(Session::INTERNAL),
        Admin::at(ADMIN).filter(Session::HOST),
        Admin::at(ADMIN).sortable(Session::DATA),
    ] {
        assert!(matches!(
            site().mount(sessions().admin(invalid)).project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

async fn page(client: &mut Client, path: &str) -> Result<String> {
    let result = client.get(path).await?.expect_status(200);
    Ok(result.text()?.replace("&#x2f;", "/").replace("&amp;", "&"))
}

fn rows(html: &str) -> &str {
    html.split_once("<tbody>")
        .and_then(|(_, body)| body.split_once("</tbody>"))
        .map_or("", |(body, _)| body)
}

fn link<'a>(html: &'a str, base: &str, key: &str) -> &'a str {
    html.split("href=\"")
        .skip(1)
        .filter_map(|s| s.split_once('"').map(|(href, _)| href))
        .find(|href| href.starts_with(base) && href.contains(key))
        .unwrap()
}

const SIGNAL: &str = "Signal%_&";
const PRICE: &str = "9007199254740992.03";

pub(super) async fn exercise(
    user: &mut Client,
    peer: &mut Client,
    a: UuidKey<Office>,
    b: UuidKey<Office>,
) -> Result<()> {
    let api = API.replace("{org}", &a.to_string());
    let desk = ADMIN.replace("{org}", &a.to_string());
    for (title, room, capacity, approved) in [
        ("Locked early", Some(SIGNAL), Some("0"), Some(false)),
        ("Studio", Some(SIGNAL), Some("20"), Some(false)),
        (
            "Locked Signal%_&",
            Some("Private"),
            Some("100"),
            Some(false),
        ),
        ("Balcony", Some(SIGNAL), Some("40"), Some(false)),
        ("Gallery", Some(""), None, None),
        ("Atrium", None, Some("0"), Some(true)),
        ("Tier", Some("null"), Some("40"), Some(false)),
        ("Locked last", Some(SIGNAL), Some("0"), Some(false)),
    ] {
        user.post_json(
            &api,
            json!({"title":title,"venue":room,"capacity":capacity,"approved":approved,
            "day":"2028-02-29","fee":PRICE}),
        )
        .await?
        .expect_status(201);
    }
    peer.post_json(&API.replace("{org}", &b.to_string()),
        json!({"title":"South","venue":SIGNAL,"capacity":"50","approved":false,"day":"2028-02-29","fee":PRICE})
    ).await?.expect_status(201);

    // The public API keeps its single search and flag. The desk's extra
    // parameters never become valid because the caller is staff.
    let old = user
        .get(&format!("{api}?q=Signal&live=false"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(old["items"][0]["title"], "Locked Signal%_&");
    for bad in ["approved=null", "sort=title", "venue=Studio"] {
        user.get(&format!("{api}?{bad}")).await?.expect_status(400);
    }
    let search = "q=Signal%25_%26";
    for (number, title) in [(1, "Studio"), (2, "Locked Signal"), (3, "Balcony")] {
        let html = page(user, &format!("{desk}?{search}&page={number}")).await?;
        assert!(rows(&html).contains(title));
        assert_eq!(html.contains("rel=\"next\""), number < 3);
    }
    // Hidden capacities sit before and after the visible hits. Exclude them
    // even when the searchable title itself is visible on a hidden-sort row.
    let criteria = format!("{search}&day=2028-02-29&fee={PRICE}&approved=false");
    let first = page(
        user,
        &format!("{desk}?{criteria}&sort=-capacity&result=old"),
    )
    .await?;
    assert!(rows(&first).contains("Balcony"));
    assert!(first.contains("aria-sort=\"descending\""));
    assert!(first.contains("value=\"-capacity\" selected"));
    assert!(first.contains("value=\"false\" selected"));
    assert!(first.contains("name=\"venue\"") && first.contains("Location"));
    let next = link(&first, &desk, "page=2");
    let second = page(user, next).await?;
    assert!(rows(&second).contains("Studio") && !second.contains("rel=\"next\""));
    let language = link(&second, &desk, "lang=en");
    let ascending = link(&second, &desk, "sort=capacity");
    for url in [next, language, ascending] {
        for pair in [search, "day=2028-02-29", PRICE, "approved=false"] {
            assert!(url.contains(pair));
        }
        assert!(!url.contains("result="));
    }
    assert!(language.contains("page=2") && language.contains("sort=-capacity"));
    assert!(rows(&page(user, language).await?).contains("Studio"));
    assert!(!ascending.contains("page="));
    assert!(rows(&page(user, ascending).await?).contains("Studio"));

    for (criteria, title) in [
        ("venue:blank=null", "Atrium"),
        ("venue:blank=empty", "Gallery"),
        ("venue=null", "Tier"),
        ("approved=null", "Gallery"),
        ("capacity:blank=null", "Gallery"),
        ("capacity=0&approved=true", "Atrium"),
        ("sort=capacity", "Atrium"),
        ("sort=capacity&page=3", "Balcony"),
        ("sort=capacity&page=4", "Tier"),
        ("sort=capacity&page=5", "Gallery"),
    ] {
        assert!(
            rows(&page(user, &format!("{desk}?{criteria}")).await?).contains(title),
            "{criteria}"
        );
    }
    for empty in [
        "q=Private",
        "q=South",
        "q=signal",
        "venue=Private",
        "capacity=100",
        "fee=9007199254740992.04",
    ] {
        assert!(
            rows(&page(user, &format!("{desk}?{empty}")).await?).is_empty(),
            "{empty}"
        );
    }
    for bad in [
        "day=2027-02-29",
        "approved=1",
        "capacity=00",
        "venue=x&venue:blank=null",
        "fee=0.001",
        "sort=day",
        "sort=-seats",
        "sort=title&sort=capacity",
        "live=false",
        "room=Private",
    ] {
        user.get(&format!("{desk}?{bad}")).await?.expect_status(400);
    }

    let other = ADMIN.replace("{org}", &b.to_string());
    let limited = page(user, &other).await?;
    assert!(rows(&limited).contains("South"));
    assert!(!limited.contains("Location") && !limited.contains("capacity"));
    assert!(rows(&page(user, &format!("{other}?{search}")).await?).is_empty());
    for hidden in [
        "sort=venue",
        "sort=-capacity",
        "venue=Private",
        "capacity=50",
    ] {
        user.get(&format!("{other}?{hidden}"))
            .await?
            .expect_status(403);
    }
    Ok(())
}
