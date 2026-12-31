//! Exercise independent public and admin controls through organization routes.
//! A hidden value must not affect a search result, page boundary or sort position.
use super::{Member, Office, manager};
use nuages::{Client, prelude::*};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static DECISIONS: AtomicUsize = AtomicUsize::new(0);
static ACTOR_FIELDS: AtomicUsize = AtomicUsize::new(0);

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
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        action == Action::Edit && manager(actor)
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        ACTOR_FIELDS.fetch_add(1, Relaxed);
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(manager) {
            fields.hide(Self::ROOM);
            fields.hide(Self::SEATS);
        }
        fields
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, fields| {
        DECISIONS.fetch_add(1, Relaxed);
        if row.title.starts_with("Locked") {
            fields.hide(Self::ROOM);
            fields.hide(Self::SEATS);
        }
    });
}

const API: &str = "/api/places/{org}/sessions/";
const ADMIN: &str = "/review/{org}/sessions/";
const DIRECTORY: &str = "/api/places/{org}/directory/";
const DIRECTORY_PAGE: &str = "/places/{org}/directory/";

fn base() -> Resource<Session> {
    Resource::new()
        .membership(Session::OFFICE, Member::USER, Member::ACTIVE, |m| {
            Some(if m.manager { "manager" } else { "reader" })
        })
        .page_size(1)
        .with_schema(
            Schema::new()
                .field(
                    Session::ROOM,
                    FieldOptions::new().alias("venue").label("Location"),
                )
                .field(Session::SEATS, FieldOptions::new().alias("capacity")),
        )
}

fn sessions() -> Resource<Session> {
    base()
        .name("district.sessions")
        .api(API)
        .search(Session::TITLE)
        .filter_by(Session::LIVE)
        .order_by_expr(Session::ID.asc())
}

fn directory() -> Resource<Session> {
    base()
        .name("district.directory")
        .api(DIRECTORY)
        .pages(DIRECTORY_PAGE)
        .read_only()
        .search(Session::TITLE)
        .search(Session::ROOM)
        .filter_by_as(Session::APPROVED, "approval")
        .filter_by(Session::SEATS)
        .filter_by(Session::ROOM)
        .filter_by(Session::DAY)
        .filter_by(Session::FEE)
        .sortable(Session::TITLE)
        .sortable(Session::SEATS)
        .order_by_expr((Session::APPROVED.desc(), Session::TITLE.asc()))
}

pub(super) fn register(app: App) -> App {
    let desk = Admin::at(ADMIN)
        .column(Session::TITLE)
        .column(Session::ROOM)
        .column(Session::SEATS)
        .list_edit(Session::ROOM)
        .list_edit(Session::SEATS)
        .search(Session::TITLE)
        .search(Session::ROOM)
        .filter_by(Session::APPROVED)
        .filter_by(Session::DAY)
        .filter_by(Session::FEE)
        .filter_by(Session::ROOM)
        .filter_by(Session::SEATS)
        .sortable(Session::TITLE)
        .sortable(Session::SEATS)
        .sortable(Session::ROOM);
    app.mount(sessions().admin(desk)).mount(directory())
}

#[test]
fn invalid_admin_controls_fail_at_registration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = || App::new("Schedule").accounts(Accounts::username());
    register(site()).project(root.path())?;
    for invalid in [
        Admin::at(ADMIN).search(Session::ROOM).search(Session::ROOM),
        Admin::at(ADMIN).filter_by(Session::INTERNAL),
        Admin::at(ADMIN).filter_by(Session::HOST),
        Admin::at(ADMIN).sortable(Session::DATA),
        Admin::at(ADMIN)
            .column(Session::TITLE)
            .sortable(Session::ROOM),
        Admin::at(ADMIN).list_edit(Session::DATA),
        Admin::at(ADMIN).list_edit(Session::HOST),
        Admin::at(ADMIN).list_edit(Session::OFFICE),
    ] {
        assert!(matches!(
            site().mount(sessions().admin(invalid)).project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    let limited = sessions()
        .order_by(|s| (s.title, s.room))
        .admin(Admin::at(ADMIN).column(Session::TITLE));
    assert!(matches!(
        site().mount(limited).project(root.path()),
        Err(Error::Schema(reason)) if reason.contains("room")
    ));
    // Replacing the default may reuse a column. Appending it is invalid.
    site()
        .mount(directory().order_by(|s| s.title))
        .project(root.path())?;
    for invalid in [
        directory().search(Session::TITLE),
        directory().filter_by(Session::HOST),
        directory().filter_by(Session::INTERNAL),
        directory().filter_by(Session::DATA),
        directory().filter_by_as(Session::LIVE, "capacity"),
        directory().filter_by_as(Session::LIVE, "sort"),
        directory().sortable(Session::TITLE),
        directory().order_by_expr((
            Session::APPROVED.desc(),
            Session::TITLE.asc(),
            Session::TITLE.desc(),
        )),
        directory().order_by_expr((Session::ID.asc(), Session::DAY.asc())),
    ] {
        assert!(matches!(
            site().mount(invalid).project(root.path()),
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

async fn directory_lists(
    user: &mut Client,
    manager_office: UuidKey<Office>,
    reader_office: UuidKey<Office>,
) -> Result<()> {
    let api = DIRECTORY.replace("{org}", &manager_office.to_string());
    let public = DIRECTORY_PAGE.replace("{org}", &manager_office.to_string());
    let criteria =
        format!("q=Signal%25_%26&day=2028-02-29&fee={PRICE}&approval=false&sort=-capacity");
    for (query, title) in [
        ("page=1", "Atrium"),
        ("page=2", "Balcony"),
        ("page=8", "Gallery"),
        ("q=Signal%25_%26&page=2", "Locked Signal%_&"),
        ("approval=null", "Gallery"),
        ("capacity:blank=null", "Gallery"),
        ("venue:blank=empty", "Gallery"),
        ("venue:blank=null", "Atrium"),
        ("venue=null", "Tier"),
        ("capacity=0&approval=true", "Atrium"),
        ("sort=capacity&page=3", "Balcony"),
        ("sort=capacity&page=4", "Tier"),
        (criteria.as_str(), "Balcony"),
    ] {
        let result = user
            .get(&format!("{api}?{query}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(result["items"][0]["title"], title, "{query}");
    }
    for query in ["q=Private", "q=South", "capacity=100", "venue=Private"] {
        let result = user
            .get(&format!("{api}?{query}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(result["items"], json!([]), "{query}");
    }
    for query in [
        "approved=true",
        "approval=1",
        "venue=x&venue:blank=null",
        "capacity=00",
        "day=2027-02-29",
        "sort=seats",
        "sort=fee",
        "sort=capacity&sort=title",
    ] {
        user.get(&format!("{api}?{query}"))
            .await?
            .expect_status(400);
    }
    let first = page(user, &format!("{public}?{criteria}")).await?;
    assert!(first.contains("Balcony"));
    assert!(first.contains(&format!("action=\"{public}\"")));
    assert!(first.contains("name=\"approval\"") && first.contains("name=\"venue:blank\""));
    assert!(first.contains("value=\"-capacity\" selected"));
    let next = link(&first, &public, "page=2");
    for part in ["q=Signal%25_%26", "approval=false", "sort=-capacity", PRICE] {
        assert!(next.contains(part), "{next}");
    }
    let second = page(user, next).await?;
    assert!(second.contains("Studio") && !second.contains("rel=\"next\""));

    let limited = DIRECTORY.replace("{org}", &reader_office.to_string());
    for query in ["sort=capacity", "venue=Signal", "capacity=50"] {
        user.get(&format!("{limited}?{query}"))
            .await?
            .expect_status(403);
    }
    let result = user
        .get(&format!("{limited}?q=Signal"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(result["items"], json!([]));

    let spec = user.get("/openapi.json").await?.expect_status(200).json()?;
    let params = spec["paths"][DIRECTORY]["get"]["parameters"]
        .as_array()
        .unwrap();
    let schema = |key: &str| params.iter().find(|p| p["name"] == key).unwrap()["schema"].clone();
    assert_eq!(schema("approval")["enum"], json!(["true", "false", "null"]));
    assert_eq!(schema("venue:blank")["enum"], json!(["null", "empty"]));
    assert_eq!(schema("capacity:blank")["enum"], json!(["null"]));
    assert_eq!(schema("capacity")["format"], "int64-decimal");
    assert_eq!(schema("fee")["format"], "decimal");
    assert_eq!(schema("day")["format"], "date");
    assert_eq!(
        schema("sort")["enum"],
        json!(["title", "-title", "capacity", "-capacity"])
    );
    Ok(())
}

pub(super) async fn exercise(
    app: &Application,
    operator: Key<User>,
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
    let other_record = peer.post_json(&API.replace("{org}", &b.to_string()),
        json!({"title":"South","venue":SIGNAL,"capacity":"50","approved":false,"day":"2028-02-29","fee":PRICE})
    ).await?.expect_status(201).json()?;
    directory_lists(user, a, b).await?;

    // The first session in title order is visible. Counting the ticket
    // capacity as an input also masks every "Locked" session.
    let mut report = app.snapshot_for(operator).await?;
    let mut selected = report
        .resource::<Session>("district.directory")?
        .in_organization(a)
        .order_by_expr((Session::TITLE.asc(), Session::SEATS.asc()));
    DECISIONS.store(0, Relaxed);
    assert!(selected.exists().await?);
    assert_eq!(DECISIONS.load(Relaxed), 1);
    assert!(
        !selected
            .refine(Session::TITLE.contains("Locked"))
            .exists()
            .await?
    );
    assert!(!selected.refine(Session::TITLE.eq("South")).exists().await?);
    report.commit().await?;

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
    let mut first_page_cost = None;
    for (number, title) in [(1, "Studio"), (2, "Locked Signal"), (3, "Balcony")] {
        DECISIONS.store(0, Relaxed);
        ACTOR_FIELDS.store(0, Relaxed);
        let html = page(user, &format!("{desk}?{search}&page={number}")).await?;
        // One hidden prefix, visible items and one lookahead (hidden at the end).
        // HTML, revision controls and the list editor reuse the same mask.
        assert_eq!(DECISIONS.load(Relaxed), number + 2);
        let checks = ACTOR_FIELDS.load(Relaxed);
        assert!(checks > 0);
        assert_eq!(checks, *first_page_cost.get_or_insert(checks));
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
    // The editor carries the original filters, sort and page, but not the
    // one-time bulk receipt. Only this office's current match is eligible.
    let editor = link(&first, &format!("{desk}edit-list/"), "sort=-capacity");
    assert!(editor.contains(search) && !editor.contains("result="));
    let controls = page(user, editor).await?;
    assert!(controls.contains("Balcony") && !controls.contains("Studio"));
    let language = link(&controls, &format!("{desk}edit-list/"), "lang=en");
    assert!(language.contains(search) && language.contains("sort=-capacity"));
    let selected = controls
        .split_once("name=\"selected\" value=\"")
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap();
    let (id, _) = selected.split_once(':').unwrap();
    let field = format!("row:{id}:capacity");
    assert!(controls.contains(&field) && controls.contains(&format!("row:{id}:venue:blank")));
    let foreign = other_record["id"].as_str().unwrap();
    user.post_form(
        editor,
        &[
            ("selected", &format!("{foreign}:1")),
            (&format!("row:{foreign}:capacity"), "13"),
        ],
    )
    .await?
    .expect_status(403);
    for key in ["office", "host", "seats"] {
        user.post_form(
            editor,
            &[
                ("selected", selected),
                (&field, "41"),
                (&format!("row:{id}:{key}"), "1"),
            ],
        )
        .await?
        .expect_status(403);
    }
    let saved = user
        .post_form(editor, &[("selected", selected), (&field, "41")])
        .await?
        .expect_status(303);
    assert_eq!(
        saved.header("location"),
        Some(editor.replace("edit-list/", "").as_str())
    );
    let changed = user
        .get(&format!("{api}{id}/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(changed["capacity"], "41");
    assert_eq!(changed["version"], 2);
    assert_eq!(changed["venue"], SIGNAL);
    user.get(&format!("{other}edit-list/"))
        .await?
        .expect_status(403);
    peer.get(&format!("{other}edit-list/"))
        .await?
        .expect_status(403);
    Ok(())
}
