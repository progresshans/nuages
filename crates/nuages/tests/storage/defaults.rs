//! A caller can choose omission, an explicit value or (on optional fields)
//! NULL. Only omission on creation uses the database default.
use nuages::prelude::*;
use serde_json::json;

#[tokio::test]
async fn db_clock_upgrade_keeps_old_rows_and_never_calls_application_defaults() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn sequence() -> Result<i64> {
        Ok(CALLS.fetch_add(1, Ordering::Relaxed) as i64 + 1)
    }
    #[derive(Model)]
    #[model(name = "archive.Entry", table = "archive_entry")]
    struct Before {
        id: Key<Self>,
        serial: i64,
        created: UtcDateTime,
    }
    #[derive(Model)]
    #[model(name = "archive.Entry", table = "archive_entry")]
    struct Entry {
        id: Key<Self>,
        #[column(default_fn=sequence)]
        serial: i64,
        #[column(db_default=now())]
        created: UtcDateTime,
    }
    let root = tempfile::tempdir()?;
    let old = App::new("Archive").model::<Before>().project(root.path())?;
    old.migrations().make()?;
    old.migration_command("apply").await?;
    let app = old.start().await?;
    let stamp = "2001-01-01T00:00:00Z".parse()?;
    app.scope(Before::create([
        Before::SERIAL.set(99),
        Before::CREATED.set(stamp),
    ]))
    .await?;
    app.close().await;
    let new = App::new("Archive").model::<Entry>().project(root.path())?;
    new.migrations()
        .make_with(&[Upgrade::literal_default::<Entry>("created")])?;
    new.migration_command("apply").await?;
    assert!(new.migrations().make()?.is_none());
    let app = new.start().await?;
    app.scope(async {
        let old = Entry::query().one().await?;
        assert_eq!((old.serial, old.created), (99, stamp));
        assert_eq!(CALLS.load(Ordering::Relaxed), 0);
        let current = Entry::create([]).await?;
        assert_eq!(current.serial, 1);
        assert!(current.created > stamp);
        let explicit = Entry::create([Entry::SERIAL.set(50)]).await?;
        assert_eq!(explicit.serial, 50);
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
        Ok(())
    })
    .await?;
    app.close().await;
    Ok(())
}

#[derive(Model)]
#[model(name = "publishing.Stamp", table = "publishing_stamp")]
struct ExistingStamp {
    id: Key<Self>,
    title: String,
    created: UtcDateTime,
    changed: UtcDateTime,
    version: Revision,
}

#[derive(Model)]
#[model(name = "publishing.Stamp", table = "publishing_stamp")]
#[schema(fields(id, title, created, changed, version))]
struct Stamp {
    id: Key<Self>,
    title: String,
    #[column(auto_now_add)]
    created: UtcDateTime,
    #[column(auto_now)]
    changed: UtcDateTime,
    version: Revision,
}

impl Policy for Stamp {
    const STAFF_PERMISSIONS: bool = true;
}

#[tokio::test]
async fn automatic_clocks_preserve_old_rows_and_reject_user_input() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = || {
        App::new("Publishing")
            .accounts(Accounts::username())
            .commands()
    };
    let legacy = site().model::<ExistingStamp>().project(root.path())?;
    legacy.migrations().make()?;
    legacy.migration_command("apply").await?;
    let app = legacy.start().await?;
    let original: UtcDateTime = "2001-02-03T04:05:06Z".parse()?;
    let row = app
        .scope(ExistingStamp::create([
            ExistingStamp::TITLE.set("Old".into()),
            ExistingStamp::CREATED.set(original),
            ExistingStamp::CHANGED.set(original),
        ]))
        .await?;
    app.close().await;

    let stamps = Resource::<Stamp>::new()
        .name("publishing.stamps")
        .api("/stamps/");
    #[cfg(feature = "html")]
    let stamps = stamps.default_admin();
    let project = site().mount(stamps).project(root.path())?;
    assert!(project.migrations().make()?.is_none());
    let spec = project.describe();
    for (path, method) in [("/stamps/", "post"), ("/stamps/{id}/", "patch")] {
        let input =
            &spec["paths"][path][method]["requestBody"]["content"]["application/json"]["schema"];
        assert!(input["properties"].get("title").is_some());
        assert!(input["properties"].get("created").is_none());
        assert!(input["properties"].get("changed").is_none());
    }
    let app = project.start().await?;
    let user = app
        .test_staff::<Stamp>("proofreader", &Permission::ALL)
        .await?;
    let mut client = user.login().await?;
    let item = format!("/stamps/{}/", row.id);
    let before = client.get(&item).await?.expect_status(200).json()?;
    assert_eq!(before["created"], json!(original));
    assert_eq!(before["changed"], json!(original));
    client
        .post_json("/stamps/", json!({"title":"Forged","created":original}))
        .await?
        .expect_status(403);
    client
        .patch_json(
            &item,
            json!({"title":"Forged","version":1,"changed":original}),
        )
        .await?
        .expect_status(403);
    let updated = client
        .patch_json(&item, json!({"title":"New","version":1}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(updated["created"], json!(original));
    assert_ne!(updated["changed"], json!(original));
    assert_eq!(updated["version"], 2);
    let inserted = client
        .post_json("/stamps/", json!({"title":"Fresh"}))
        .await?
        .expect_status(201)
        .json()?;
    assert!(inserted["created"].is_string());
    assert_eq!(inserted["changed"], inserted["created"]);
    #[cfg(feature = "html")]
    {
        let html = client.get("/admin/stamps/add/").await?.expect_status(200);
        let text = html.text()?;
        assert!(text.contains("name=\"title\""));
        assert!(!text.contains("name=\"created\"") && !text.contains("name=\"changed\""));
        client
            .post_form(
                "/admin/stamps/add/",
                &[("title", "Forged"), ("changed", &original.to_string())],
            )
            .await?
            .expect_status(403);
    }
    app.close().await;
    Ok(())
}

#[derive(Model)]
#[model(name = "publishing.Draft", table = "literal_draft")]
#[schema(fields(
    id,
    title,
    counter,
    note,
    amount,
    marker,
    hidden,
    pin(write_only),
    version
))]
struct Draft {
    id: Key<Self>,
    #[column(default = "A&B\n한글")]
    title: String,
    #[column(default = 9007199254740993)]
    counter: i64,
    #[column(default = "")]
    note: Option<String>,
    #[column(default = -42)]
    amount: Option<i64>,
    #[column(default = "")]
    marker: String,
    #[column(default = "policy-internal")]
    hidden: String,
    #[column(default = "write-internal")]
    pin: Option<String>,
    #[column(private, default = "storage-internal")]
    internal: String,
    version: Revision,
}

impl Policy for Draft {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(_: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        fields.hide(Self::HIDDEN);
        fields
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
}

#[tokio::test]
async fn declared_defaults_match_create_only_openapi_and_form_initials() -> Result<()> {
    let root = tempfile::tempdir()?;
    let drafts = Resource::<Draft>::new().api("/api/drafts/");
    #[cfg(feature = "html")]
    let drafts = drafts.pages("/drafts/");
    let project = App::new("Publishing")
        .accounts(Accounts::username())
        .mount(drafts)
        .project(root.path())?;
    let spec = project.describe();
    assert!(!spec.to_string().contains("-internal"));
    let input = &spec["paths"]["/api/drafts/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(input.get("required").is_none());
    let props = &input["properties"];
    assert_eq!(props["counter"]["default"], "9007199254740993");
    assert_eq!(props["amount"]["default"], "-42");
    assert_eq!(props["note"]["default"], "");
    assert_eq!(props["marker"]["minLength"], 1);
    assert_eq!(props["marker"]["x-insert-default"], "");
    let patch = &spec["paths"]["/api/drafts/{id}/"]["patch"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert!(patch["properties"]["counter"].get("default").is_none());

    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("draft_author", &password).await?;
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"draft_author","password":password}),
        )
        .await?
        .expect_status(200);
    let row = client
        .post_json("/api/drafts/", json!({}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(row["title"], "A&B\n한글");
    assert_eq!(row["counter"], "9007199254740993");
    assert_eq!(row["amount"], "-42");
    assert_eq!(row["note"], "");
    assert_eq!(row["marker"], "");
    assert!(!row.to_string().contains("-internal"));
    let item = format!("/api/drafts/{}/", row["id"].as_str().unwrap());
    let updated = client
        .patch_json(
            &item,
            json!({"version":1,"amount":null,"note":null,"counter":"0"}),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert!(updated["amount"].is_null() && updated["note"].is_null());
    assert_eq!(updated["counter"], "0");
    let updated = client
        .patch_json(&item, json!({"version":2,"note":""}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(updated["note"], "");
    assert!(updated["amount"].is_null());
    assert_eq!(updated["counter"], "0");
    for bad in [
        json!({"counter":null}),
        json!({"title":""}),
        json!({"marker":""}),
    ] {
        client
            .post_json("/api/drafts/", bad)
            .await?
            .expect_status(422);
    }

    #[cfg(feature = "html")]
    {
        let form = client.get("/drafts/new/").await?.expect_status(200);
        let body = form.text()?;
        assert!(body.contains("A&amp;B\n한글"));
        assert!(body.contains(r#"value="9007199254740993""#));
        assert!(body.contains(r#"value="-42""#));
        assert!(!body.contains("-internal"));
        let rejected = client
            .post_form("/drafts/new/", &[("title", "")])
            .await?
            .expect_status(422);
        assert!(rejected.text()?.contains("9007199254740993"));
        let created = client
            .post_form(
                "/drafts/new/",
                &[
                    ("title", "A&B\r\n한글"),
                    ("counter", "9007199254740993"),
                    ("amount", ""),
                    ("note", ""),
                    ("note:blank", "empty"),
                    ("marker", "set"),
                    ("pin", ""),
                ],
            )
            .await?
            .expect_status(303);
        let detail = created.header("location").unwrap();
        let saved = client
            .get(&format!("/api{detail}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(saved["title"], "A&B\n한글");
        assert!(saved["amount"].is_null());
        assert_eq!(saved["note"], "");
        assert_eq!(saved["marker"], "set");
    }
    app.close().await;
    Ok(())
}
