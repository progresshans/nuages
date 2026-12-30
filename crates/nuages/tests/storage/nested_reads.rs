//! Publish a directory over existing storage. The embedded speaker and
//! office have no endpoints or unrestricted storage access after publication.
use nuages::prelude::*;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Model)]
#[model(name = "directory.Office", table = "dir_office")]
#[schema(fields(label, capacity, host(fields(username)), backup(fields(id, username))))]
struct Office {
    id: Key<Self>,
    label: String,
    capacity: i64,
    #[column(on_delete=Restrict)]
    host: Ref<User>,
    #[column(on_delete=Restrict)]
    backup: Option<Ref<User>>,
    #[column(private)]
    notes: String,
}

impl Policy for Office {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(Actor::is_staff) {
            fields.hide(Self::HOST);
            fields.hide(Self::BACKUP);
        }
        fields
    }
}

#[derive(Model)]
#[model(name = "directory.Speaker", table = "dir_speaker")]
#[schema(fields(id, name, phone, office, editor(fields(username))))]
struct Speaker {
    id: UuidKey<Self>,
    name: String,
    phone: String,
    #[column(on_delete=Restrict)]
    office: Ref<Office>,
    #[column(from_actor,on_delete=Restrict)]
    editor: Ref<User>,
    active: bool,
    listed: bool,
}

impl Policy for Speaker {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::ACTIVE.eq(true)
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !actor.is_some_and(Actor::is_staff) {
            fields.hide(Self::ID);
            fields.hide(Self::PHONE);
        }
        fields
    }
    const FIELD_MASKS: &'static [FieldMask<Self>] = &[
        Self::NAME.hide_if(|row, _| row.name == "Anonymous"),
        Self::ID.hide_if(|row, _| row.name == "Anonymous"),
    ];
}

#[derive(Model)]
#[model(name = "directory.Talk", table = "dir_talk")]
#[schema(fields(
    id,
    title,
    speaker(read_only),
    requester(fields(id, username)),
    reviewer(fields(id, username)),
    version
))]
struct Talk {
    id: Key<Self>,
    title: String,
    #[column(on_delete=Restrict)]
    speaker: Option<UuidRef<Speaker>>,
    #[column(from_actor, on_delete=Restrict)]
    requester: Ref<User>,
    #[column(on_delete=Restrict)]
    reviewer: Option<Ref<User>>,
    version: Revision,
}

impl Policy for Talk {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, actor, fields| {
        if row.title == "Redacted" {
            fields.hide(Self::SPEAKER);
            fields.hide(Self::REVIEWER);
        }
        if row.title == "Closing" && actor.is_some_and(|reader| !reader.is_staff()) {
            fields.hide(Self::ID);
        }
    });
    fn can_admin(actor: &Actor) -> bool {
        actor.is_staff()
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        actor.is_staff() && action == Action::Edit
    }
}

#[derive(Model)]
#[model(name = "directory.Note", table = "dir_note")]
#[schema(fields(id, talk, body, listed, author(fields(username))))]
struct Note {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    talk: Ref<Talk>,
    body: String,
    listed: bool,
    #[column(from_actor, on_delete=Restrict)]
    author: Ref<User>,
}

impl Policy for Note {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if actor.is_none() {
            fields.deny_aggregate(Self::BODY);
        } else if actor.is_some_and(Actor::is_staff) {
            fields.deny_aggregate(Self::TALK);
        }
        fields
    }
    const FIELD_MASKS: &'static [FieldMask<Self>] = &[
        Self::AUTHOR.hide_if(|row, actor| actor.is_none() && row.body == "two"),
        Self::TALK.visible_when(Self::LISTED),
    ];
}

schema!(PublicKey for Speaker, fields(id,name), read_only);
schema!(NameOnly for Speaker, fields(name), read_only);
schema!(Badge for Speaker, fields(name,phone,office,editor), read_only);
schema!(Location for Office, fields(label,capacity,host,backup), read_only);
schema!(Card for Talk, fields(id,speaker), read_only);
schema!(Title for Talk, fields(id,title), read_only);
schema!(TalkLabel for Talk, fields(title), read_only);

fn speakers() -> Resource<Speaker> {
    Resource::new().narrow(|_| Speaker::LISTED.eq(true))
}

pub(super) fn register(app: App, published: bool) -> App {
    if !published {
        return app
            .model::<Office>()
            .model::<Speaker>()
            .model::<Talk>()
            .model::<Note>();
    }
    let talks = Resource::<Talk>::new()
        .api("/talks/")
        .search(Talk::TITLE)
        .with_schema(Schema::new().computed_text(
            "listing",
            "Listing",
            &["title", "speaker"],
            |row| {
                Some(format!(
                    "{} · {}",
                    row["title"].as_str()?,
                    row["speaker"]["name"].as_str()?
                ))
            },
        ))
        .nested(Talk::SPEAKER, speakers().read_as::<NameOnly>());
    #[cfg(feature = "html")]
    let talks = talks
        .pages("/schedule/")
        .admin(Admin::at("/directory/").column(Talk::SPEAKER));
    let badges = Resource::<Talk>::new()
        .name("directory.Badges")
        .read_as::<Card>()
        .nested(
            Talk::SPEAKER,
            speakers()
                .read_as::<Badge>()
                .with_schema(
                    Schema::new().computed_text("contact", "Contact", &["phone"], |row| {
                        Some(format!("Phone {}", row["phone"].as_str()?))
                    }),
                )
                .nested(
                    Speaker::OFFICE,
                    Resource::<Office>::new().read_as::<Location>().with_schema(
                        Schema::new()
                            .field(Office::CAPACITY, FieldOptions::new().alias("seats"))
                            .computed_text("welcome", "Welcome", &["host"], |row| {
                                Some(format!("Ask {}", row["host"]["username"].as_str()?))
                            }),
                    ),
                ),
        )
        .api("/badges/")
        .view(
            Route::list(
                "speaker_cards",
                "/by-speaker/{speaker}/",
                |view: ListView<Talk>| async move {
                    let key = view.path_uuid::<Speaker>("speaker")?;
                    let mut cards = view.objects().for_parent(Talk::SPEAKER, key)?;
                    // This projection includes a name, but its public schema omits
                    // the speaker ID. Do not match that private key on any path.
                    assert_eq!(cards.count().await?, 0);
                    assert!(!cards.exists().await?);
                    // A shared report must retain the parent visibility
                    // check rather than rebuilding a query for all talks.
                    view.json(nuages::ReadScope::page(&mut cards, 1).await?)
                },
            )
            .uuid("speaker")
            .public(),
        )
        .view(Route::list(
            "talk_cards",
            "/cards/",
            |ctx: ListView<Talk>| async move { ctx.json(ctx.objects().page(ctx.page()?).await?) },
        ));
    let titles = Resource::<Talk>::new()
        .name("directory.Titles")
        .read_as::<Title>()
        .nested(Talk::SPEAKER, speakers().read_as::<NameOnly>())
        .api("/titles/");
    let program = Resource::<Talk>::new()
        .name("directory.Program")
        .read_only()
        .nested(Talk::SPEAKER, speakers().read_as::<PublicKey>())
        .api("/program/");
    let notes = Resource::<Note>::new()
        .read_only()
        .nested(Note::TALK, Resource::<Talk>::new().read_as::<Title>())
        .api("/notes/")
        .view(Route::list("directory.preview", "/note-preview/{id}/", batches::preview).public());
    let labels = Resource::<Note>::new()
        .name("directory.LabelNotes")
        .read_only()
        .nested(Note::TALK, Resource::<Talk>::new().read_as::<TalkLabel>())
        .api("/label-notes/");
    app.mount(talks)
        .mount(badges)
        .mount(titles)
        .mount(program)
        .mount(notes)
        .mount(labels)
}

#[test]
fn embedded_projection_is_explicit_and_unambiguous() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = |r: Resource<Talk>| {
        App::new("Schedule")
            .accounts(Accounts::username())
            .model::<Office>()
            .model::<Speaker>()
            .mount(r)
            .project(root.path())
    };
    let talks = || Resource::<Talk>::new().api("/talks/");
    let names = || speakers().read_as::<NameOnly>();
    let raw = project(talks().read_only())?.describe();
    assert_eq!(
        output(&raw["paths"], "/talks/{id}/")["speaker"]["format"],
        "uuid"
    );
    project(talks().nested(Talk::SPEAKER, names()))?;
    for invalid in [
        talks()
            .read_as::<Title>()
            .with_schema(Schema::new().computed_text("listing", "Listing", &["speaker"], |_| None)),
        talks()
            .nested(Talk::SPEAKER, names())
            .with_schema(
                Schema::new().computed_text("speaker_id", "Speaker", &["title"], |_| None),
            ),
        talks().nested(Talk::SPEAKER, speakers().read_only()),
        talks().nested(Talk::SPEAKER, names().api("/people/")),
        talks().nested(Talk::SPEAKER, names().default_api()),
        talks()
            .nested(Talk::SPEAKER, names())
            .nested(Talk::SPEAKER, names()),
        talks().nested(
            Column::<Talk, Option<UuidRef<Speaker>>>::__new(Talk::TITLE.field()),
            names(),
        ),
    ] {
        assert!(matches!(project(invalid), Err(Error::Schema(_))));
    }
    // The office model has no public id. It can be displayed but cannot
    // authorize assigning an existing office by a client-supplied key.
    let writable = Resource::<Speaker>::new().api("/people/").nested(
        Speaker::OFFICE,
        Resource::<Office>::new().read_as::<Location>(),
    );
    assert!(matches!(
        App::new("Directory")
            .accounts(Accounts::username())
            .mount(writable)
            .project(root.path()),
        Err(Error::Schema(_))
    ));
    Ok(())
}

pub(super) struct Directory {
    first: Key<Talk>,
    second: Key<Talk>,
    speaker: UuidKey<Speaker>,
    hidden: [UuidKey<Speaker>; 3],
    requester: Key<User>,
    reviewer: Key<User>,
    password: String,
}

pub(super) async fn seed(app: &Application) -> Result<Directory> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = app.auth()?.create_user("curator", &password).await?;
    app.auth()?.set_staff(actor.id, true).await?;
    let requester = actor.key_for::<User>().unwrap();
    let reviewer = app
        .auth()?
        .create_user("reviewer", &password)
        .await?
        .key_for::<User>()
        .unwrap();
    let mut tx = app.transaction().await?;
    let office = tx
        .insert(vec![
            Office::LABEL.set("Library".into()),
            Office::CAPACITY.set(120),
            Office::HOST.set(Ref::new(requester)),
            Office::BACKUP.set(None),
            Office::NOTES.set("internal notes".repeat(1024)),
        ])
        .await?
        .id;
    let person = |name: &str, active, listed| {
        vec![
            Speaker::NAME.set(name.into()),
            Speaker::PHONE.set("private-number".into()),
            Speaker::OFFICE.set(Ref::new(office)),
            Speaker::EDITOR.set(Ref::new(actor.key_for::<User>().unwrap())),
            Speaker::ACTIVE.set(active),
            Speaker::LISTED.set(listed),
        ]
    };
    let speaker = tx.insert(person("Leila", true, true)).await?.id;
    let inactive = tx.insert(person("Retired", false, true)).await?.id;
    let withheld = tx.insert(person("Internal", true, false)).await?.id;
    let anonymous = tx.insert(person("Anonymous", true, true)).await?.id;
    let talk = |title: &str, id: Option<UuidKey<Speaker>>| {
        vec![
            Talk::TITLE.set(title.into()),
            Talk::SPEAKER.set(id.map(UuidRef::new)),
            Talk::REQUESTER.set(Ref::new(requester)),
            Talk::REVIEWER.set(matches!(title, "Opening" | "Redacted").then(|| Ref::new(reviewer))),
        ]
    };
    let first = tx.insert(talk("Opening", Some(speaker))).await?.id;
    let second = tx.insert(talk("Closing", Some(speaker))).await?.id;
    tx.insert_many(vec![
        talk("Inactive", Some(inactive)),
        talk("Unlisted", Some(withheld)),
        talk("TBA", None),
        talk("No name", Some(anonymous)),
        talk("Redacted", Some(speaker)),
    ])
    .await?;
    let note = |key, text: &str| {
        vec![
            Note::TALK.set(Ref::new(key)),
            Note::BODY.set(text.into()),
            Note::LISTED.set(text != "withheld"),
            Note::AUTHOR.set(Ref::new(requester)),
        ]
    };
    tx.insert_many(vec![
        note(first, "one"),
        note(second, "two"),
        note(first, "three"),
        note(first, "withheld"),
    ])
    .await?;
    tx.commit().await?;
    Ok(Directory {
        first,
        second,
        speaker,
        hidden: [inactive, withheld, anonymous],
        requester,
        reviewer,
        password,
    })
}

// Use the query runner's SQLx subscriber without retaining statements or values.
static PREVIEW_READS: AtomicUsize = AtomicUsize::new(0);
static QUERIES: AtomicUsize = AtomicUsize::new(0);
static OFFICE_READS: AtomicUsize = AtomicUsize::new(0);
static OFFICE_NOTES: AtomicUsize = AtomicUsize::new(0);
static OFFICE_ACCOUNTS: AtomicUsize = AtomicUsize::new(0);
pub(super) fn observe(statement: &str) {
    if ["dir_note", "dir_talk", "dir_speaker"]
        .iter()
        .any(|table| statement.contains(table))
    {
        PREVIEW_READS.fetch_add(1, Ordering::Relaxed);
    }
    if statement.contains("dir_speaker") || statement.contains("dir_office") {
        QUERIES.fetch_add(1, Ordering::Relaxed);
    }
    if statement.contains("dir_office")
        && let Some((columns, _)) = statement.split_once(" FROM ")
    {
        OFFICE_READS.fetch_add(1, Ordering::Relaxed);
        if columns.contains("notes") || columns.contains('*') {
            OFFICE_NOTES.fetch_add(1, Ordering::Relaxed);
        }
        if columns.contains("host_id")
            || columns.contains("backup_id")
            || columns.contains("username")
        {
            OFFICE_ACCOUNTS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn output<'a>(paths: &'a Value, path: &str) -> &'a Value {
    &paths[path]["get"]["responses"]["200"]["content"]["application/json"]["schema"]["properties"]
}

fn check_spec(paths: &Value) {
    let detail = output(paths, "/talks/{id}/");
    let person = &detail["speaker"];
    assert_eq!(detail["requester"]["type"], "object");
    assert_eq!(detail["reviewer"]["type"], json!(["object", "null"]));
    assert_eq!(detail["reviewer"]["readOnly"], true);
    assert_eq!(detail["listing"]["readOnly"], true);
    assert_eq!(person["type"], json!(["object", "null"]));
    assert_eq!(person["readOnly"], true);
    assert_eq!(person["properties"].as_object().unwrap().len(), 1);
    assert_eq!(person["properties"]["name"]["type"], "string");
    for (path, method) in [("/talks/", "post"), ("/talks/{id}/", "patch")] {
        let input = &paths[path][method]["requestBody"]["content"]["application/json"]["schema"]["properties"];
        assert!(input["title"].is_object() && input.get("speaker").is_none());
        assert!(input.get("requester").is_none() && input.get("reviewer").is_none());
    }
    let cards = &output(paths, "/cards/")["items"]["items"]["properties"];
    assert_eq!(cards, output(paths, "/badges/{id}/"));
    assert_eq!(cards["speaker"]["properties"]["contact"]["readOnly"], true);
    assert!(cards.get("listing").is_none());
    let office = &cards["speaker"]["properties"]["office"]["properties"];
    assert!(office["label"].is_object() && office.get("id").is_none());
    assert!(output(paths, "/titles/{id}/").get("speaker").is_none());
}

async fn previews(app: &Application, data: &Directory) -> Result<()> {
    let mut tx = app.snapshot().await?;
    let mut notes = tx
        .resource::<Note>(Note::NAME)?
        .order_by_expr(Note::ID.desc());
    PREVIEW_READS.store(0, Ordering::Relaxed);
    assert!(notes.prefetch(Note::TALK, &[], 1).await?.is_empty());
    assert_eq!(PREVIEW_READS.load(Ordering::Relaxed), 0);
    let missing = Key::<Talk>::new(9999)?;
    let pages = notes
        .prefetch(
            Note::TALK,
            &[data.first, data.second, data.first, missing],
            1,
        )
        .await?;
    assert_eq!(PREVIEW_READS.swap(0, Ordering::Relaxed), 2);
    assert_eq!(pages.len(), 3);
    let first = &pages[&data.first];
    assert!(first.has_next);
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0]["body"], "three");
    assert_eq!(first.items[0]["author"]["username"], "curator");
    assert_eq!(first.items[0]["talk"]["title"], "Opening");
    assert_eq!(pages[&data.second].items[0]["body"], "two");
    // Neither the ordering key nor the reference can be hidden. SQL may
    // limit by parent, but must still apply the child's output mask.
    assert!(pages[&data.second].items[0].get("author").is_none());
    assert!(!pages[&data.second].has_next);
    assert!(pages[&missing].items.is_empty() && !pages[&missing].has_next);
    let speakers = [data.speaker];
    // A related "id" must never be mistaken for the resource's local key.
    let mut related = tx
        .resource::<Note>(Note::NAME)?
        .order_by(|n| n.talk.id.asc());
    assert!(matches!(
        nuages::data::assert_queries(0, related.count()).await,
        Err(Error::Forbidden)
    ));
    let anonymous = tx
        .resource::<Talk>("directory.Program")?
        .prefetch(Talk::SPEAKER, &speakers, 1)
        .await?;
    assert!(anonymous[&data.speaker].items.is_empty());
    assert!(matches!(
        tx.resource::<Talk>("directory.Titles")?
            .prefetch(Talk::SPEAKER, &[], 1)
            .await,
        Err(Error::Forbidden)
    ));
    tx.commit().await?;

    let mut staff = app.snapshot_for(data.requester).await?;
    // The two talks share a speaker and office. Their nested keys are
    // internal joins, never public fields. Read each relation once.
    let mut badges = staff.resource::<Talk>("directory.Badges")?;
    let requested = [data.second, data.first, missing, data.second];
    let (rows, stats) = nuages::data::measure_queries(badges.get_many(&requested)).await;
    let rows = rows?;
    assert_eq!((stats.statements, stats.rows_returned), (3, 4));
    assert_eq!(rows[0].as_ref(), Some(&badges.get(data.second).await?));
    assert_eq!(rows[1].as_ref(), Some(&badges.get(data.first).await?));
    assert_eq!(rows[0], rows[3]);
    assert!(rows[2].is_none());
    let speaker = &rows[0].as_ref().unwrap()["speaker"];
    assert!(speaker.get("id").is_none() && speaker["office"].get("id").is_none());
    assert_eq!(speaker["office"]["label"], "Library");

    // Even a staff member cannot group a projection that omits the ID.
    let omitted = staff
        .resource::<Talk>("directory.Badges")?
        .prefetch(Talk::SPEAKER, &speakers, 1)
        .await?;
    assert!(omitted[&data.speaker].items.is_empty());
    let mut talks = staff
        .resource::<Talk>("directory.Program")?
        .order_by_expr(Talk::ID.desc());
    let mut ids = data.hidden.to_vec();
    ids.push(data.speaker);
    PREVIEW_READS.store(0, Ordering::Relaxed);
    let pages = talks.prefetch(Talk::SPEAKER, &ids, 1).await?;
    assert_eq!(PREVIEW_READS.swap(0, Ordering::Relaxed), 2);
    // The newest row hides its speaker. Skip it before limiting each group.
    assert_eq!(pages[&data.speaker].items[0]["title"], "Closing");
    assert!(pages[&data.speaker].has_next);
    for key in data.hidden {
        assert!(pages[&key].items.is_empty() && !pages[&key].has_next);
    }
    let opening = talks
        .refine(Talk::TITLE.eq("Opening"))
        .prefetch(Talk::SPEAKER, &speakers, 1)
        .await?;
    assert_eq!(opening[&data.speaker].items[0]["title"], "Opening");
    assert!(!opening[&data.speaker].has_next);
    staff.commit().await
}

mod batches;

pub(super) async fn exercise(app: &Application, data: &Directory) -> Result<()> {
    previews(app, data).await?;
    batches::exercise(app, data).await?;
    let mut tx = app.transaction().await?;
    assert!(matches!(
        tx.get(&QuerySet::<Speaker>::new(Filter::all()), data.speaker)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        tx.count(&QuerySet::<Office>::new(Filter::all())).await,
        Err(Error::Forbidden)
    ));
    tx.rollback().await?;
    let mut client = app.client();
    let spec = client
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    check_spec(&spec["paths"]);
    let url = format!("/talks/{}/", data.first);
    let id = data.speaker.to_string();
    let by_id = client
        .get(&format!("/by-speaker/{id}/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(by_id, json!({"items":[], "page":1, "has_next":false}));
    let opening = client.get(&url).await?.expect_status(200).json()?;
    assert_eq!(
        opening["requester"],
        json!({"id":data.requester,"username":"curator"})
    );
    assert_eq!(
        opening["reviewer"],
        json!({"id":data.reviewer,"username":"reviewer"})
    );
    let search = client
        .get("/talks/?q=Opening")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(search["items"], json!([opening]));
    QUERIES.store(0, Ordering::Relaxed);
    let list = client.get("/talks/").await?.expect_status(200).json()?;
    assert_eq!(QUERIES.swap(0, Ordering::Relaxed), 1);
    assert!(!list.to_string().contains(&id));
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 7);
    for item in items {
        assert_eq!(item["requester"], opening["requester"]);
        match item["title"].as_str().unwrap() {
            "Opening" => assert_eq!(item["reviewer"], opening["reviewer"]),
            "Redacted" => assert!(item.get("reviewer").is_none()),
            _ => assert_eq!(item.get("reviewer"), Some(&Value::Null)),
        }
        match item["title"].as_str().unwrap() {
            title @ ("Opening" | "Closing") => {
                assert_eq!(item["speaker"], json!({"name":"Leila"}));
                assert_eq!(item["listing"], format!("{title} · Leila"));
                continue;
            }
            "Redacted" => assert!(item.get("speaker").is_none()),
            _ => assert_eq!(item.get("speaker"), Some(&Value::Null)),
        }
        assert!(item.get("listing").is_none());
    }
    let titles = client.get("/titles/").await?.expect_status(200).json()?;
    assert!(titles["items"][0].get("speaker").is_none());
    assert_eq!(QUERIES.swap(0, Ordering::Relaxed), 0);
    OFFICE_READS.store(0, Ordering::Relaxed);
    OFFICE_NOTES.store(0, Ordering::Relaxed);
    OFFICE_ACCOUNTS.store(0, Ordering::Relaxed);
    let badge = client
        .get(&format!("/badges/{}/", data.first))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(QUERIES.swap(0, Ordering::Relaxed), 2);
    assert_eq!(OFFICE_READS.swap(0, Ordering::Relaxed), 1);
    assert_eq!(OFFICE_NOTES.load(Ordering::Relaxed), 0);
    assert_eq!(OFFICE_ACCOUNTS.load(Ordering::Relaxed), 0);
    assert_eq!(
        badge,
        json!({"id":data.first,"speaker":{
            "name":"Leila","office":{"label":"Library","seats":"120"},"editor":{"username":"curator"}
        }})
    );
    client.get("/cards/").await?.expect_status(401);
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"curator","password":data.password}),
        )
        .await?
        .expect_status(200);
    QUERIES.store(0, Ordering::Relaxed);
    let cards = client.get("/cards/").await?.expect_status(200).json()?;
    assert_eq!(QUERIES.load(Ordering::Relaxed), 2);
    assert_eq!(OFFICE_READS.load(Ordering::Relaxed), 1);
    assert_eq!(OFFICE_NOTES.load(Ordering::Relaxed), 0);
    assert_eq!(OFFICE_ACCOUNTS.load(Ordering::Relaxed), 1);
    let card = cards["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == badge["id"])
        .unwrap();
    assert_eq!(card["speaker"]["phone"], "private-number");
    assert_eq!(card["speaker"]["contact"], "Phone private-number");
    assert_eq!(
        card["speaker"]["office"],
        json!({
            "label":"Library", "seats":"120", "host":{"username":"curator"},
            "backup":null, "welcome":"Ask curator"
        })
    );
    assert!(!cards.to_string().contains(&id));
    client
        .patch_json(&url, json!({"version":1,"reviewer":data.requester}))
        .await?
        .expect_status(403);
    for denied in [json!({"name":"Changed"}), json!(id)] {
        client
            .patch_json(&url, json!({"version":1,"speaker":denied}))
            .await?
            .expect_status(403);
    }
    let changed = client
        .patch_json(&url, json!({"version":1,"title":"Introduction"}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(changed["speaker"], json!({"name":"Leila"}));
    assert_eq!(changed["listing"], "Introduction · Leila");
    assert_eq!(changed["version"], 2);
    assert_eq!(client.get(&url).await?.expect_status(200).json()?, changed);
    #[cfg(feature = "html")]
    for path in [
        "/schedule/",
        "/directory/",
        &format!("/schedule/{}/", data.first),
    ] {
        let response = client.get(path).await?.expect_status(200);
        let html = response.text()?;
        assert!(html.contains("Leila"));
        assert_eq!(html.contains("Introduction · Leila"), path != "/directory/");
        assert!(!html.contains(&id) && !html.contains("private-number"));
    }
    Ok(())
}

#[test]
fn an_implicit_nested_key_cannot_assign_a_second_reference() -> Result<()> {
    #[derive(Model)]
    #[model(name = "directory.Pair", table = "dir_pair")]
    #[schema(fields(id, speaker, speaker_id, version))]
    struct Pair {
        id: Key<Self>,
        #[column(on_delete = Restrict)]
        speaker: UuidRef<Speaker>,
        #[column(on_delete = Restrict)]
        speaker_id: UuidRef<Speaker>,
        version: Revision,
    }

    impl Policy for Pair {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
    }

    let root = tempfile::tempdir()?;
    let project = |schema| {
        App::new("Directory")
            .accounts(Accounts::username())
            .model::<Office>()
            .mount(
                Resource::<Pair>::new()
                    .api("/pairs/")
                    .with_schema(schema)
                    .nested(Pair::SPEAKER, speakers().read_as::<NameOnly>()),
            )
            .project(root.path())
    };
    let disambiguated = project(Schema::new().field(
        Pair::SPEAKER,
        FieldOptions::new().relation_key("first_speaker"),
    ))?
    .describe();
    let create = &disambiguated["paths"]["/pairs/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert_eq!(create["required"], json!(["first_speaker", "speaker_id"]));
    assert!(
        matches!(project(Schema::new()), Err(Error::Schema(message)) if message.contains("speaker_id"))
    );
    Ok(())
}
