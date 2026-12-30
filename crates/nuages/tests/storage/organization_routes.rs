//! A UUID office owns integer stories. One staff member edits office A
//! and reads B in the same session. Policy never supplies the tenant filter.
use nuages::{Client, prelude::*};
use serde_json::{Value, json};

#[cfg(feature = "html")]
#[path = "admin_listing.rs"]
mod admin_listing;

const API: &str = "/api/places/{org}/stories/";
const CUSTOM: &str = "/api/places/{org}/brief/{id}/";
const EDITOR: &str = "district_editor";

#[derive(Model)]
#[model(name = "district.Office", table = "district_office")]
struct Office {
    id: UuidKey<Self>,
    name: String,
}

#[derive(Model)]
#[model(name = "district.Member", table = "district_member", scope = office, unique(office, user))]
struct Member {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    office: UuidRef<Office>,
    #[column(on_delete = Restrict)]
    user: Ref<User>,
    #[column(default = true)]
    active: bool,
    manager: bool,
}

#[derive(Model)]
#[model(name = "district.Story", table = "district_story", scope = office, audit = Required)]
#[schema(fields(id, title, memo, live, version))]
struct Story {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    office: UuidRef<Office>,
    title: String,
    memo: Option<String>,
    #[column(default = false)]
    live: bool,
    version: Revision,
}

#[cfg(feature = "html")]
#[derive(Model)]
#[model(name = "district.Note", table = "district_note", scope = office, audit = Required)]
#[schema(fields(id, story(create_only), body, version))]
struct Note {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    office: UuidRef<Office>,
    #[column(on_delete = Restrict)]
    story: Ref<Story>,
    body: String,
    version: Revision,
}

#[cfg(feature = "html")]
impl Policy for Note {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(manager) {
            fields.hide(Self::BODY);
        }
        fields
    }
    fn can_admin(actor: &Actor) -> bool {
        manager(actor)
    }
    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        manager(actor)
            && action == Action::Edit
            && actor.organization::<Office>() == Some(self.office.id())
    }
}

#[derive(Model)]
#[model(name = "district.Edit", table = "district_edit", scope = office)]
struct Edit {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    office: UuidRef<Office>,
    #[column(on_delete = Restrict)]
    story: Ref<Story>,
    previous: i64,
}

// A second read-only presentation embeds an existing scoped story.
// A foreign key for an article in another office must not be accepted.
#[derive(Model)]
#[model(name="district.Feature",table="district_feature",scope=office)]
#[schema(fields(id, story))]
struct Feature {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    office: UuidRef<Office>,
    #[column(on_delete=Restrict)]
    story: Ref<Story>,
}
impl Policy for Feature {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }
}
schema!(Headline for Story,fields(title,memo),read_only);

const HEADLINES: ResourceHandle<Feature> = ResourceHandle::new("district.headlines");

#[derive(FromQuery)]
#[from_query(Feature)]
struct FeatureKey {
    id: UuidKey<Feature>,
}

fn features() -> Resource<Feature> {
    Resource::new().membership(Feature::OFFICE, Member::USER, Member::ACTIVE, |m| {
        Some(if m.manager { "manager" } else { "reader" })
    })
}

fn manager(actor: &Actor) -> bool {
    actor.organization_role::<Office>() == Some("manager")
}

impl Policy for Story {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(manager) {
            fields.hide(Self::MEMO);
        }
        fields
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, actor, fields| {
        if !actor.is_some_and(manager) && row.memo.is_some() {
            fields.hide(Self::LIVE);
        }
    });
    fn can_create(actor: &Actor) -> bool {
        manager(actor)
    }
    fn allows(&self, actor: &Actor, _: Action) -> bool {
        manager(actor)
    }
    fn can_view_history(&self, actor: &Actor) -> bool {
        manager(actor)
    }
    fn can_admin(actor: &Actor) -> bool {
        manager(actor)
    }
}

async fn record_edit(mut view: WriteView<Story>) -> Result<Saved<Story>> {
    let office = view
        .actor()
        .organization::<Office>()
        .ok_or(Error::Forbidden)?;
    let id = Key::<Story>::from_object_id(view.id().ok_or(Error::Internal)?)?;
    let version = view.expected().ok_or(Error::Internal)?;
    let log = view
        .insert(vec![
            Edit::STORY.set(Ref::new(id)),
            Edit::PREVIOUS.set(version.get()),
        ])
        .await?;
    if log.office.id() != office {
        return Err(Error::Forbidden);
    }
    view.save().await
}

fn office_role(member: &Member) -> Option<&str> {
    Some(if member.manager { "manager" } else { "reader" })
}

fn stories() -> Resource<Story> {
    Resource::new().name("district.stories").membership(
        Story::OFFICE,
        Member::USER,
        Member::ACTIVE,
        office_role,
    )
}

async fn brief(mut view: ListView<Story>) -> Result<Response> {
    let org = view.path_uuid::<Office>("org")?;
    let id = view.path_key::<Story>("id")?;
    if view.require_user()?.organization::<Office>() != Some(org) {
        return Err(Error::Forbidden);
    }
    let count = view.objects().count().await?;
    let page = view.objects().page(1).await?;
    let item = view.get(id).await?.clone();
    if count != 1
        || page.items.as_slice() != std::slice::from_ref(&item)
        || view.get(id).await? != &item
    {
        return Err(Error::Internal);
    }
    view.json(page)
}

async fn reverse(ctx: Context) -> Result<Response> {
    let org = ctx.param("org")?;
    let id = ctx.param("id")?;
    let target = "stories_detail";
    for params in [
        &[("id", id)][..],
        &[("org", org)],
        &[("org", "1"), ("id", id)],
        &[("org", org), ("id", org)],
        &[("org", org), ("id", id), ("org", org)],
    ] {
        if ctx.url_for(target, params).is_ok() {
            return Err(Error::Internal);
        }
    }
    ctx.json(ctx.url_for(target, &[("id", id), ("org", org)])?)
}

pub(super) fn register(app: App) -> App {
    #[cfg(feature = "html")]
    let app = admin_listing::register(app).admin_site_for::<Office>("/review/{org}/");
    let resource = stories()
        .api(API)
        .search(Story::TITLE)
        .filter_by(Story::LIVE)
        .on_update(record_edit)
        .view(Route::list("district.brief", CUSTOM, brief).uuid("org"))
        // Even a handler that issues no query requires active membership.
        .view(
            Route::list("district.empty", "/brief/{org}/", |view| async move {
                view.json(json!({"items":[],"page":1,"has_next":false}))
            })
            .uuid("org"),
        );
    #[cfg(feature = "html")]
    let notes = Resource::<Note>::new()
        .membership(Note::OFFICE, Member::USER, Member::ACTIVE, office_role)
        .api("/api/places/{org}/notes/")
        .search(Note::BODY)
        .admin(Admin::at("/review/{org}/notes/"));
    #[cfg(feature = "html")]
    let resource = resource
        .pages("/places/{org}/stories/")
        .admin(
            Admin::at("/review/{org}/stories/")
                .history_with_names()
                .column(Story::TITLE)
                .column(Story::MEMO)
                .inline("notes", Note::STORY, notes, 1),
        )
        .admin_page("brief", "Office brief", |view| async move {
            let org = view.path_uuid::<Office>("org")?;
            let actor = view.require_user()?;
            if actor.organization::<Office>() != Some(org) || !manager(actor) {
                return Err(Error::Internal);
            }
            let count = view.objects().count().await?;
            let page = view.objects().page(view.page()?).await?;
            view.json(json!({"count":count, "rows":page.items}))
        });
    #[cfg(feature = "images")]
    let resource = resource.cover(ImageOptions::default());
    app.model::<Office>()
        .model::<Member>()
        .model::<Edit>()
        .mount(resource)
        .mount(
            features()
                .api("/api/places/{org}/features/")
                .narrow(|actor| {
                    if actor.is_some_and(manager) {
                        Filter::all()
                    } else {
                        Filter::none()
                    }
                }),
        )
        .mount(
            features()
                .name("district.headlines")
                .read_only()
                .api("/api/places/{org}/headlines/")
                .page_size(1)
                .nested(
                    Feature::STORY,
                    Resource::<Story>::new().read_as::<Headline>(),
                ),
        )
        .route(
            Route::get(
                "district.link",
                "/story-links/{org}/{id}/",
                || json!({"type":"string"}),
                reverse,
            )
            .uuid("org"),
        )
}

#[test]
fn every_entry_point_requires_the_declared_organization_key() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = |r| {
        App::new("Offices")
            .accounts(Accounts::username())
            .audit_scopes()
            .model::<Office>()
            .model::<Member>()
            .mount(r)
            .api_only()
            .project(root.path())
    };
    project(stories().api(API))?;
    for invalid in [
        stories().default_api(),
        stories().api(API).default_pages(),
        stories().api(API).default_admin(),
        stories().api("/stories/"),
        stories().api("/places/{org}/{org}/"),
        stories().api("/places/{org}-stories/"),
        stories().api("/places/{org}/{id}/"),
        stories().api(API).pages("/places/{office}/stories/"),
        stories().api(API).admin(Admin::at("/review/")),
        stories().api(API).view(Route::list("wrong", CUSTOM, brief)),
        stories()
            .api(API)
            .view(Route::list("wrong", CUSTOM, brief).slug("org")),
        stories()
            .api(API)
            .view(Route::list("wrong", CUSTOM, brief).uuid("org").public()),
        stories()
            .api(API)
            .view(Route::list("wrong", "/brief/{id}/", brief)),
    ] {
        assert!(matches!(project(invalid), Err(Error::Schema(_))));
    }
    Ok(())
}

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

fn api(org: UuidKey<Office>) -> String {
    format!("/api/places/{org}/stories/")
}

fn spec(doc: &Value) {
    let paths = &doc["paths"];
    for (path, method) in [
        (API, "get"),
        (API, "post"),
        ("/api/places/{org}/stories/{id}/", "get"),
        (CUSTOM, "get"),
    ] {
        let action = &paths[path][method];
        assert_eq!(action["security"], json!([{"session":[]}]));
        let param = |key: &str| {
            action["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["in"] == "path" && p["name"] == key)
                .unwrap()
        };
        assert_eq!(param("org")["schema"]["format"], "uuid");
        if path.contains("{id}") {
            assert_eq!(param("id")["schema"]["pattern"], "^[1-9][0-9]*$");
        }
    }
    let fields =
        &paths[API]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"];
    assert!(fields.get("office").is_none() && fields.get("org").is_none());
}

pub(super) struct Offices {
    password: String,
    a: UuidKey<Office>,
    b: UuidKey<Office>,
    reader: Value,
}

impl Offices {
    pub(super) async fn reopen(self, app: &Application) -> Result<()> {
        let mut user = login(app, EDITOR, &self.password).await?;
        user.get(&format!("/places/{}/stories/", self.b))
            .await?
            .expect_status(404);
        user.get(&format!("/review/{}/stories/", self.b))
            .await?
            .expect_status(404);
        user.get(&format!("/review/{}/stories/pages/brief/", self.b))
            .await?
            .expect_status(404);
        user.get(&format!("/review/{}/sessions/edit-list/", self.b))
            .await?
            .expect_status(404);
        user.get(&api(self.a)).await?.expect_status(404);
        assert_eq!(
            user.get(&api(self.b)).await?.expect_status(200).json()?["items"],
            json!([self.reader])
        );
        spec(&user.get("/openapi.json").await?.expect_status(200).json()?);
        Ok(())
    }
}

#[cfg(feature = "html")]
async fn personal_history(
    app: &Application,
    user: &mut Client,
    me: Key<User>,
    a: UuidKey<Office>,
    b: UuidKey<Office>,
) -> Result<()> {
    let own = user.get(&format!("/review/{a}/")).await?.expect_status(200);
    let html = own.text()?;
    assert!(html.contains("data-action=\"create\"") && html.contains("data-action=\"edit\""));
    assert!(!html.contains("A-private") && !html.contains("North revised"));
    // Give the same account access to the same resource in B. B has a
    // different writer. Neither that write nor our own A events can appear.
    for manager in [true, false] {
        let mut tx = app.transaction().await?;
        tx.scope(b)?;
        let members = QuerySet::new(Member::USER.belongs_to(me));
        let member = tx.one(&members).await?;
        tx.update(
            &members,
            member.id,
            None,
            vec![Member::MANAGER.set(manager)],
        )
        .await?;
        tx.commit().await?;
        if manager {
            let other = user.get(&format!("/review/{b}/")).await?.expect_status(200);
            assert!(
                other
                    .text()?
                    .replace("&#x2f;", "/")
                    .contains(&format!("/review/{b}/stories/"))
            );
            assert!(!other.text()?.contains("data-action="));
        }
    }
    Ok(())
}

#[cfg(feature = "html")]
async fn pages(
    client: &mut Client,
    peer: &mut Client,
    a: UuidKey<Office>,
    b: UuidKey<Office>,
    id: &str,
    outside: &str,
) -> Result<UuidKey<Note>> {
    let list = format!("/places/{a}/stories/");
    let detail = format!("{list}{id}/");
    let admin = format!("/review/{a}/stories/");
    let change = format!("{admin}{id}/change/");
    let page = client
        .get(&format!("{list}?q=North&live=false"))
        .await?
        .expect_status(200);
    let html = page.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
    assert!(html.contains(&detail) && html.contains(&admin));
    assert!(html.contains(&format!("{list}new/")) && !html.contains("{org}"));
    let language = html
        .split("href=\"")
        .filter_map(|s| s.split('"').next())
        .find(|url| {
            url.starts_with(&list)
                && url.contains("lang=en")
                && url.contains("live=false")
                && url.contains("q=North")
        })
        .unwrap();
    client.get(language).await?.expect_status(200);
    let admin_page = client.get(&admin).await?.expect_status(200);
    let brief = format!("{admin}pages/brief/");
    let html = admin_page.text()?.replace("&#x2f;", "/");
    assert!(html.contains(&change) && html.contains(&brief));
    let report = client.get(&brief).await?.expect_status(200).json()?;
    assert_eq!(
        report,
        json!({"count":1, "rows":[{"title":"North revised","memo":"A-private"}]})
    );
    client
        .get(&format!("/review/{b}/stories/pages/brief/"))
        .await?
        .expect_status(403);
    client
        .get(&format!("/review/{b}/stories/"))
        .await?
        .expect_status(403);
    let notes = |org: UuidKey<Office>| format!("/api/places/{org}/notes/");
    let foreign = peer
        .post_json(&notes(b), json!({"story":outside,"body":"South brief"}))
        .await?
        .expect_status(201)
        .json()?;
    let south = foreign["id"].as_str().unwrap();
    let other = format!("{}{south}/", notes(b));
    let update = client
        .post_form(
            &change,
            &[
                ("title", "North edition"),
                ("version", "2"),
                ("inline.notes.0.body", "North brief"),
            ],
        )
        .await?
        .expect_status(303);
    assert_eq!(update.header("location"), Some(admin.as_str()));
    let page = client.get(&change).await?.expect_status(200);
    assert!(page.text()?.contains("North brief"));
    assert!(!page.text()?.contains(south) && !page.text()?.contains("South brief"));
    let rows = client.get(&notes(a)).await?.expect_status(200).json()?;
    assert_eq!(rows["items"].as_array().unwrap().len(), 1);
    assert_eq!(rows["items"][0]["story"], id);
    // Access to the search column depends only on the current membership.
    // A manager can search within A but cannot search B in the same session.
    let found = client
        .get(&format!("{}?q=brief", notes(a)))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(found, rows);
    client
        .get(&format!("{}?q=brief", notes(b)))
        .await?
        .expect_status(403);
    let south_matches = peer
        .get(&format!("{}?q=brief", notes(b)))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(south_matches["items"], json!([foreign]));
    let note = rows["items"][0]["id"].as_str().unwrap().parse()?;
    // The editor can see the B key as a reader. Neither its body nor
    // write access follows that key back to the A admin.
    let limited = client.get(&other).await?.expect_status(200).json()?;
    assert_eq!(limited["id"], south);
    assert!(limited.get("body").is_none());
    client
        .post_form(
            &change,
            &[
                ("title", "Forged"),
                ("version", "3"),
                ("inline.notes.0.id", south),
                ("inline.notes.0.version", "1"),
                ("inline.notes.0.body", "Cross-office edit"),
            ],
        )
        .await?
        .expect_status(404);
    assert_eq!(peer.get(&other).await?.expect_status(200).json()?, foreign);
    let edit = format!("{detail}edit/");
    let result = client
        .post_form(&edit, &[("title", "North amended"), ("version", "3")])
        .await?
        .expect_status(303);
    assert_eq!(result.header("location"), Some(detail.as_str()));
    Ok(note)
}

#[cfg(feature = "images")]
async fn image(
    client: &mut Client,
    a: UuidKey<Office>,
    b: UuidKey<Office>,
    detail: &str,
    version: i64,
) -> Result<String> {
    use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
    let mut png = vec![];
    PngEncoder::new(&mut png)
        .write_image(&[19, 37, 71, 255], 1, 1, ColorType::Rgba8.into())
        .unwrap();
    let cover = format!("{detail}cover/");
    let saved = client
        .upload(&cover, version, &png, "image/png")
        .await?
        .expect_status(200)
        .json()?;
    for key in ["display_url", "thumbnail_url"] {
        let url = saved[key].as_str().unwrap();
        assert!(url.contains(&format!("/places/{a}/stories/")));
        client.get(url).await?.expect_status(200);
        client
            .get(&url.replace(&a.to_string(), &b.to_string()))
            .await?
            .expect_status(404);
    }
    Ok(saved["display_url"].as_str().unwrap().to_owned())
}

async fn membership_cursors(
    app: &Application,
    reader: Key<User>,
    peer: Key<User>,
    north: UuidKey<Office>,
    south: UuidKey<Office>,
    expected: [UuidKey<Feature>; 2],
) -> Result<()> {
    // Selecting only IDs gives both actors the same columns and predicates.
    // The reader has access to both offices. Each check opens a fresh
    // snapshot so a prior transaction's locked scope cannot reject it.
    let key = CursorKey::generate()?;
    let mut read = app.snapshot_for(reader).await?;
    let mut links = HEADLINES
        .read(&mut read)?
        .in_organization(south)
        .select::<FeatureKey>();
    let first = links.cursor_page(&key, None).await?;
    let token = first.next.ok_or(Error::Internal)?;
    let last = links.cursor_page(&key, Some(&token)).await?;
    assert_eq!((first.items.len(), last.items.len()), (1, 1));
    assert!(last.next.is_none());
    let returned = [first.items[0].id, last.items[0].id];
    assert!(expected.iter().all(|id| returned.contains(id)));
    read.commit().await?;

    for (actor, office) in [(reader, north), (peer, south)] {
        let mut read = app.snapshot_for(actor).await?;
        let mut links = HEADLINES
            .read(&mut read)?
            .in_organization(office)
            .select::<FeatureKey>();
        assert!(matches!(
            links.cursor_page(&key, Some(&token)).await,
            Err(Error::Invalid("cursor"))
        ));
        read.commit().await?;
    }
    Ok(())
}

pub(super) async fn exercise(app: &Application) -> Result<Offices> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let alice = app.auth()?.create_user(EDITOR, &password).await?;
    app.auth()?.set_staff(alice.id, true).await?;
    let bob = app.auth()?.create_user("district_peer", &password).await?;
    let mut tx = app.transaction().await?;
    let a = tx.insert(vec![Office::NAME.set("North".into())]).await?.id;
    let b = tx.insert(vec![Office::NAME.set("South".into())]).await?.id;
    tx.scope(a)?;
    let me = alice.key_for::<User>().unwrap();
    let member = tx
        .insert(vec![
            Member::USER.set(Ref::new(me)),
            Member::MANAGER.set(true),
        ])
        .await?;
    tx.commit().await?;
    let mut tx = app.transaction().await?;
    tx.scope(b)?;
    for (user, manager) in [(me, false), (bob.key_for::<User>().unwrap(), true)] {
        tx.insert(vec![
            Member::USER.set(Ref::new(user)),
            Member::MANAGER.set(manager),
        ])
        .await?;
    }
    tx.commit().await?;

    let mut guest = app.client();
    spec(
        &guest
            .get("/openapi.json")
            .await?
            .expect_status(200)
            .json()?,
    );
    guest.get(&api(a)).await?.expect_status(401);
    guest.get(&format!("/brief/{b}/")).await?.expect_status(401);
    let mut user = login(app, EDITOR, &password).await?;
    let mut peer = login(app, "district_peer", &password).await?;
    #[cfg(feature = "html")]
    {
        let home = format!("/review/{a}/");
        let reply = user.get(&home).await?.expect_status(200);
        let links = reply.text()?.replace("&#x2f;", "/");
        assert!(links.contains(&format!("{home}stories/")));
        assert!(links.contains(&format!("{home}stories/pages/brief/")));
        assert!(!links.contains(&b.to_string()));
        peer.get(&format!("/review/{b}/")).await?.expect_status(403);
        user.get("/review/1/").await?.expect_status(404);
        let desk = user
            .get(&format!("{home}stories/"))
            .await?
            .expect_status(200);
        assert!(
            desk.text()?
                .replace("&#x2f;", "/")
                .contains(&format!("href=\"{home}\""))
        );
    }
    // A manager of B without staff status must not enter the handler either.
    #[cfg(feature = "html")]
    peer.get(&format!("/review/{b}/stories/pages/brief/"))
        .await?
        .expect_status(403);
    for invalid in [
        "1",
        "disabled",
        "00000000-0000-0000-0000-00000000000A",
        "%FF",
    ] {
        user.get(&format!("/api/places/{invalid}/stories/"))
            .await?
            .expect_status(404);
    }
    let north = user
        .post_json(&api(a), json!({"title":"North","memo":"A-private"}))
        .await?
        .expect_status(201)
        .json()?;
    let south = peer
        .post_json(&api(b), json!({"title":"South","memo":"B-private"}))
        .await?
        .expect_status(201)
        .json()?;
    // A local command selects a real membership, never just a raw scope.
    let mut cmd = app.command(me).await?;
    let name = "district.stories";
    assert!(matches!(
        cmd.resource::<Story>(name)?.count().await,
        Err(Error::Forbidden)
    ));
    let mut south_report = cmd.resource::<Story>(name)?.in_organization(b);
    let records = south_report.page(1).await?;
    assert_eq!(south_report.count().await?, 1);
    assert_eq!(records.items.len(), 1);
    assert_eq!(records.items[0]["title"], "South");
    assert!(records.items[0].get("memo").is_none());
    // An opaque per-row mask cannot guarantee a visible key.
    assert!(matches!(
        south_report
            .cursor_page(&CursorKey::generate()?, None)
            .await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        cmd.resource::<Story>(name)?
            .filter_expr(Story::LIVE.eq(false))
            .count()
            .await?,
        0
    );
    assert!(matches!(
        cmd.resource::<Story>(name)?
            .in_organization(a)
            .count()
            .await,
        Err(Error::Forbidden)
    ));
    cmd.rollback().await?;
    let id = north["id"].as_str().unwrap();
    let outside = south["id"].as_str().unwrap();
    let detail = format!("{}{id}/", api(a));
    let remote = format!("{}{outside}/", api(b));
    assert_eq!(
        user.get(&format!("/story-links/{a}/{id}/"))
            .await?
            .expect_status(200)
            .json()?,
        detail
    );
    assert_eq!(north["memo"], "A-private");
    assert!(north.get("office").is_none());
    user.get(&format!("{}{a}/", api(a)))
        .await?
        .expect_status(404);
    let wrong = format!("{}{outside}/", api(a));
    user.get(&wrong).await?.expect_status(404);
    user.patch_json(&wrong, json!({"title":"cross","version":1}))
        .await?
        .expect_status(404);
    user.post_json(&api(a), json!({"title":"wrong","office":b}))
        .await?
        .expect_status(403);
    user.post_json(&api(b), json!({"title":"no"}))
        .await?
        .expect_status(403);
    user.patch_json(&remote, json!({"title":"no","version":1}))
        .await?
        .expect_status(403);
    let reader = user.get(&remote).await?.expect_status(200).json()?;
    assert_eq!(reader, json!({"id":outside,"title":"South","version":1}));
    assert_eq!(
        user.get(&format!("{}?q=South&live=false", api(a)))
            .await?
            .json()?["items"],
        json!([])
    );
    let private_flag = user
        .get(&format!("{}?live=false", api(b)))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(private_flag, json!({"items":[],"page":1,"has_next":false}));
    for (org, key, expected) in [(a, id, &north), (b, outside, &reader)] {
        let custom = format!("/api/places/{org}/brief/{key}/");
        assert_eq!(
            user.get(&custom).await?.expect_status(200).json()?["items"],
            json!([expected])
        );
    }
    user.get(&format!("/api/places/{a}/brief/{outside}/"))
        .await?
        .expect_status(404);
    let links = |org: UuidKey<Office>| format!("/api/places/{org}/features/");
    let headlines = |org: UuidKey<Office>| format!("/api/places/{org}/headlines/");
    user.post_json(&links(a), json!({"story":outside}))
        .await?
        .expect_status(409);
    let local_feature = user
        .post_json(&links(a), json!({"story":id}))
        .await?
        .expect_status(201)
        .json()?;
    let remote_feature = peer
        .post_json(&links(b), json!({"story":outside}))
        .await?
        .expect_status(201)
        .json()?;
    // A report must select a membership and must not group on a nested
    // foreign key even if the underlying column is model-readable.
    let mut cmd = app.command(me).await?;
    let mut features = HEADLINES.read(&mut cmd)?.in_organization(a);
    assert_eq!(features.aggregate(|f| f.id.count()).await?, 1);
    let first = local_feature["id"].as_str().unwrap().parse()?;
    let other = remote_feature["id"].as_str().unwrap().parse()?;
    let rows = features.get_many(&[first, other, first]).await?;
    assert_eq!(rows[0].as_ref(), Some(&features.get(first).await?));
    assert_eq!(rows[0], rows[2]);
    assert!(rows[1].is_none());
    assert!(matches!(
        features
            .group_by(|f| f.story)
            .annotate(|f| f.id.count())
            .all()
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        HEADLINES
            .read(&mut cmd)?
            .in_organization(b)
            .aggregate(|f| f.id.count())
            .await,
        Err(Error::Forbidden)
    ));
    cmd.rollback().await?;
    for (org, nested) in [
        (a, json!({"title":"North","memo":"A-private"})),
        (b, json!({"title":"South"})),
    ] {
        let list = user.get(&headlines(org)).await?.expect_status(200).json()?;
        let items = list["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["story"], nested);
    }
    let another = peer
        .post_json(&links(b), json!({"story":outside}))
        .await?
        .expect_status(201)
        .json()?;
    membership_cursors(
        app,
        me,
        bob.key_for::<User>().unwrap(),
        a,
        b,
        [other, another["id"].as_str().unwrap().parse()?],
    )
    .await?;
    let edited = user
        .patch_json(&detail, json!({"title":"North revised","version":1}))
        .await?
        .expect_status(200);
    let history = app.audit("district.stories", id.parse().unwrap()).await?;
    assert_eq!(history.len(), 2);
    for entry in &history {
        assert_eq!(entry.actor_id, alice.id.to_string());
        assert_eq!(
            entry.scope,
            AuditScope::Organization {
                table: Office::TABLE.into(),
                key: a.into()
            }
        );
    }
    assert_eq!(
        history[1].request_id,
        edited.header("x-request-id").unwrap()
    );
    assert_eq!(history[1].fields, ["title"]);
    #[cfg(feature = "html")]
    {
        personal_history(app, &mut user, me, a, b).await?;
        let metadata = user
            .get(&format!("/review/{a}/stories/{id}/history/"))
            .await?
            .expect_status(200);
        assert!(metadata.text()?.contains(&history[1].request_id));
        assert!(metadata.text()?.contains(EDITOR));
        assert!(!metadata.text()?.contains("A-private"));
        user.get(&format!("/review/{a}/stories/{outside}/history/"))
            .await?
            .expect_status(404);
    }
    let mut read = app.snapshot().await?;
    read.scope(a)?;
    let log = read.one(&QuerySet::new(Edit::PREVIOUS.eq(1))).await?;
    assert_eq!(log.story.id().to_string(), id);
    read.commit().await?;
    #[cfg(feature = "html")]
    admin_listing::exercise(app, me, &mut user, &mut peer, a, b).await?;
    #[cfg(feature = "html")]
    let note = pages(&mut user, &mut peer, a, b, id, outside).await?;
    #[cfg(feature = "images")]
    let photo = image(
        &mut user,
        a,
        b,
        &detail,
        if cfg!(feature = "html") { 4 } else { 2 },
    )
    .await?;

    #[cfg(feature = "html")]
    let revision = user.get(&detail).await?.expect_status(200).json()?["version"].to_string();
    let mut tx = app.transaction().await?;
    tx.scope(a)?;
    tx.update(
        &QuerySet::new(Member::USER.belongs_to(me)),
        member.id,
        None,
        vec![Member::ACTIVE.set(false)],
    )
    .await?;
    tx.commit().await?;
    user.get(&api(a)).await?.expect_status(404);
    user.get(&detail).await?.expect_status(404);
    user.get(&headlines(a)).await?.expect_status(404);
    let mut cmd = app.command(me).await?;
    assert!(matches!(
        HEADLINES
            .read(&mut cmd)?
            .in_organization(a)
            .aggregate(|f| f.id.count())
            .await,
        Err(Error::NotFound)
    ));
    cmd.rollback().await?;
    user.get(&headlines(b)).await?.expect_status(200);
    user.get(&format!("/brief/{a}/")).await?.expect_status(404);
    user.get(&format!("/brief/{b}/")).await?.expect_status(200);
    user.patch_json(&detail, json!({"title":"retained","version":1}))
        .await?
        .expect_status(404);
    #[cfg(feature = "html")]
    {
        user.post_form(
            &format!("/review/{a}/stories/{id}/change/"),
            &[
                ("title", "Revoked"),
                ("version", &revision),
                ("inline.notes.0.id", &note.to_string()),
                ("inline.notes.0.version", "1"),
                ("inline.notes.0.body", "Revoked edit"),
            ],
        )
        .await?
        .expect_status(404);
        let log = app.audit_key(Note::NAME, note).await?;
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].actor_id, alice.id.to_string());
        assert_eq!(
            log[0].scope,
            AuditScope::Organization {
                table: Office::TABLE.into(),
                key: a.into()
            }
        );
        user.get(&format!("/review/{a}/stories/{id}/history/"))
            .await?
            .expect_status(404);
        user.get(&format!("/review/{a}/stories/"))
            .await?
            .expect_status(404);
        user.get(&format!("/review/{a}/stories/pages/brief/"))
            .await?
            .expect_status(404);
        user.post_form(
            &format!("/review/{a}/sessions/edit-list/"),
            &[("selected", "1:1"), ("row:1:capacity", "12")],
        )
        .await?
        .expect_status(404);
        user.post_form(
            &format!("/places/{a}/stories/{id}/edit/"),
            &[("title", "Blocked"), ("version", "3")],
        )
        .await?
        .expect_status(404);
    }
    #[cfg(feature = "images")]
    user.get(&photo).await?.expect_status(404);
    assert_eq!(user.get(&remote).await?.expect_status(200).json()?, reader);
    user.patch_json(&remote, json!({"title":"no","version":1}))
        .await?
        .expect_status(403);
    Ok(Offices {
        password,
        a,
        b,
        reader,
    })
}
