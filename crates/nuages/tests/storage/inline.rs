//! An integer line belongs to exactly one UUID batch. A staff member
//! allowed to change the batch need not hold the line-management grant.
mod children;
mod controls;

use nuages::{Client, prelude::*};
use serde_json::{Value, json};
use std::path::Path;

const ADD: &str = "/admin/batches/add/";
const BATCHES: &str = "/api/batches/";
const LINES: &str = "/api/lines/";
const MANAGE: &str = "packing.lines";

#[derive(Model)]
#[model(name = "packing.Batch", table = "packing_batch", audit = Required)]
#[schema(fields(id, title, version))]
struct Batch {
    id: UuidKey<Self>,
    title: String,
    version: Revision,
}

impl Policy for Batch {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(user: &Actor) -> bool {
        user.is_staff()
    }
    fn can_create(user: &Actor) -> bool {
        user.is_staff()
    }
    fn allows(&self, user: &Actor, action: Action) -> bool {
        user.is_staff() && action == Action::Edit
    }
}

#[derive(Model)]
#[model(name = "packing.Line", table = "packing_line", audit = Required)]
#[schema(fields(id, batch(create_only), title, memo, version))]
struct Line {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    batch: UuidRef<Batch>,
    #[column(max_len = 12)]
    title: String,
    memo: Option<String>,
    version: Revision,
}

impl Policy for Line {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_admin(user: &Actor) -> bool {
        user.is_staff()
    }
    fn can_manage(user: &Actor) -> bool {
        user.can(MANAGE)
    }
    fn can_create(user: &Actor) -> bool {
        user.is_staff()
    }
    fn allows(&self, user: &Actor, action: Action) -> bool {
        user.is_staff() && action == Action::Edit && self.title != "Released"
    }
}

fn site(desk: Admin<Batch>) -> App {
    App::new("Packing").accounts(Accounts::username()).mount(
        Resource::<Batch>::new()
            .pages("/batches/")
            .api(BATCHES)
            .admin(desk),
    )
}

fn definition() -> App {
    let lines = Resource::<Line>::new()
        .api(LINES)
        .pages("/lines/")
        .admin(Admin::at("/admin/lines/").label("Shipping lines"))
        .notify_on_create()
        .notify_on_update();
    let desk = Admin::at("/admin/batches/").inline("lines", Line::BATCH, lines, 2);
    site(controls::attach(desk))
}

async fn login(app: &Application, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"operator","password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn setup(root: &Path, manage: bool) -> Result<(Application, Client, String)> {
    let project = definition().project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let user = app.auth()?.create_user("operator", &password).await?;
    if manage {
        app.auth()?
            .provision_staff(user.id, "packers", MANAGE)
            .await?;
    } else {
        app.auth()?.set_staff(user.id, true).await?;
    }
    let client = login(&app, &password).await?;
    Ok((app, client, password))
}

async fn read(c: &mut Client, path: &str) -> Result<Value> {
    c.get(path).await?.expect_status(200).json()
}

#[tokio::test]
async fn handle_bound_inline_keeps_the_child_policy_and_the_public_api_separate() -> Result<()> {
    const BATCH: ResourceHandle<Batch> = ResourceHandle::new("packing.batches");
    let app = App::new("Shipping")
        .accounts(Accounts::username())
        .mount(BATCH.builder().api(BATCHES))
        .admin(|admin| {
            admin.resource(BATCH).inline_with(
                "lines",
                Line::BATCH,
                Resource::<Line>::new().api(LINES).default_admin(),
                ChildWrites::new().create().update(),
            );
        })
        .test()
        .await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let user = app.auth()?.create_user("operator", &password).await?;
    app.auth()?.set_staff(user.id, true).await?;
    let mut op = login(&app, &password).await?;
    let data = &[("title", "Parcel"), ("inline.lines.0.title", "Tape")];
    op.post_form(ADD, data).await?.expect_status(403);
    assert_eq!(read(&mut op, BATCHES).await?["items"], json!([]));
    app.auth()?
        .provision_staff(user.id, "packers", MANAGE)
        .await?;
    let mut op = login(&app, &password).await?;
    op.post_form(ADD, data).await?.expect_status(303);
    assert_eq!(read(&mut op, LINES).await?["items"][0]["title"], "Tape");
    op.post_json(
        BATCHES,
        json!({"title":"Other","lines":[{"title":"private"}]}),
    )
    .await?
    .expect_status(403);
    assert_eq!(
        read(&mut op, BATCHES).await?["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    app.close().await
}

#[tokio::test]
async fn creating_a_batch_ignores_unused_rows_and_preserves_unchanged_lines() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (app, mut c, password) = setup(root.path(), true).await?;
    assert_eq!(
        c.get("/").await?.expect_status(303).header("location"),
        Some("/batches/")
    );
    let desk = c.get("/admin/batches/").await?.expect_status(200);
    assert!(desk.text()?.contains("Shipping lines"));
    let page = c.get(ADD).await?.expect_status(200);
    assert!(page.text()?.contains("Shipping lines"));
    assert!(page.text()?.contains("inline.lines.1.title"));
    assert!(!page.text()?.contains("inline.lines.0.batch"));
    let mut form = [
        ("title", "Dispatch"),
        ("inline.lines.0.title", "Longer than twelve"),
        ("inline.lines.0.memo", ""),
        ("inline.lines.0.memo:blank", "null"),
        ("inline.lines.1.title", ""),
        ("inline.lines.1.memo", ""),
        ("inline.lines.1.memo:blank", "null"),
    ];
    c.post_form(ADD, &form).await?.expect_status(422);
    assert_eq!(read(&mut c, BATCHES).await?["items"], json!([]));
    let jobs = app.jobs().unwrap();
    assert!(!jobs.deliver_one().await?);
    form[1].1 = "Crates";
    let saved = c.post_form(ADD, &form).await?.expect_status(303);
    let batches = read(&mut c, BATCHES).await?;
    let lines = read(&mut c, LINES).await?;
    assert_eq!(batches["items"].as_array().unwrap().len(), 1);
    assert_eq!(lines["items"].as_array().unwrap().len(), 1);
    let parent = batches["items"][0]["id"]
        .as_str()
        .unwrap()
        .parse::<UuidKey<Batch>>()?;
    let line = &lines["items"][0];
    let id = line["id"].as_str().unwrap();
    assert_eq!(line["title"], "Crates");
    assert_eq!(line["version"], 1);
    assert_eq!(line["batch"], parent.to_string());
    let parent_log = app.audit_key(Batch::NAME, parent).await?;
    assert_eq!(
        parent_log[0].request_id,
        saved.header("x-request-id").unwrap()
    );
    assert!(jobs.deliver_one().await?);

    let change = format!("/admin/batches/{parent}/change/");
    let mut fields = form.to_vec();
    fields[0].1 = "Dispatch B";
    fields.extend([
        ("version", "1"),
        ("inline.lines.0.id", id),
        ("inline.lines.0.version", "1"),
    ]);
    c.post_form(&change, &fields).await?.expect_status(303);
    assert_eq!(
        read(&mut c, &format!("{BATCHES}{parent}/")).await?["title"],
        "Dispatch B"
    );
    assert_eq!(read(&mut c, LINES).await?, lines);
    let log = app.audit(Line::NAME, id.parse().unwrap()).await?;
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].request_id, parent_log[0].request_id);
    assert!(!jobs.deliver_one().await?);
    app.close().await;

    // Inline installation also owns the child's standalone routes.
    let api = definition()
        .api_only()
        .project(root.path())?
        .start()
        .await?;
    let mut c = login(&api, &password).await?;
    c.get(ADD).await?.expect_status(404);
    c.get("/admin/lines/add/").await?.expect_status(404);
    assert_eq!(read(&mut c, &format!("{LINES}{id}/")).await?, *line);
    api.close().await;
    Ok(())
}

async fn create(c: &mut Client, path: &str, body: Value) -> Result<String> {
    let row = c.post_json(path, body).await?.expect_status(201).json()?;
    Ok(row["id"].as_str().unwrap().to_owned())
}

fn edit<'a>(id: &'a str, revision: &'a str) -> [(&'static str, &'a str); 5] {
    [
        ("title", "Attempt"),
        ("version", "1"),
        ("inline.lines.0.id", id),
        ("inline.lines.0.version", revision),
        ("inline.lines.0.title", "Draft"),
    ]
}

#[tokio::test]
async fn parent_authority_cannot_move_a_line_or_rebase_an_old_child_form() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (app, mut c, password) = setup(root.path(), false).await?;
    let a = create(&mut c, BATCHES, json!({"title":"A"})).await?;
    let b = create(&mut c, BATCHES, json!({"title":"B"})).await?;
    let own = create(&mut c, LINES, json!({"batch":a,"title":"Tape"})).await?;
    let foreign = create(&mut c, LINES, json!({"batch":b,"title":"Labels"})).await?;
    let change = format!("/admin/batches/{a}/change/");
    let parent = format!("{BATCHES}{a}/");
    let detail = format!("{LINES}{own}/");
    let before = read(&mut c, &parent).await?;
    c.post_form(&change, &edit(&own, "1"))
        .await?
        .expect_status(403);
    let staff = app.auth()?.find_user("operator").await?;
    app.auth()?
        .provision_staff(staff.id, "packers", MANAGE)
        .await?;
    let mut c = login(&app, &password).await?;
    c.post_form(&change, &edit(&foreign, "1"))
        .await?
        .expect_status(404);
    c.post_form(
        &change,
        &[
            ("title", "Attempt"),
            ("version", "1"),
            ("inline.lines.0.id", &own),
        ],
    )
    .await?
    .expect_status(422);
    let mut repeated = edit(&own, "1").to_vec();
    repeated.extend([
        ("inline.lines.1.id", own.as_str()),
        ("inline.lines.1.version", "1"),
        ("inline.lines.1.title", "Repeated"),
    ]);
    assert!(matches!(
        c.post_form(&change, &repeated).await?.status(),
        400 | 422
    ));
    assert_eq!(
        read(&mut c, &format!("{LINES}{foreign}/")).await?["title"],
        "Labels"
    );

    c.patch_json(&detail, json!({"version":1,"title":"Seals"}))
        .await?
        .expect_status(200);
    let conflict = c
        .post_form(&change, &edit(&own, "1"))
        .await?
        .expect_status(409);
    let html = conflict.text()?;
    assert!(html.contains(r#"name="inline.lines.0.version" value="1""#));
    assert!(html.contains(r#"value="Draft""#));
    assert_eq!(read(&mut c, &parent).await?, before);
    assert_eq!(read(&mut c, &detail).await?["title"], "Seals");
    c.post_form(&change, &edit(&own, "2"))
        .await?
        .expect_status(303);
    assert_eq!(read(&mut c, &detail).await?["title"], "Draft");
    let closed = create(&mut c, LINES, json!({"batch":a,"title":"Released"})).await?;
    let mut forged = edit(&closed, "1");
    forged[0].1 = "Rejected";
    forged[1].1 = "2";
    c.post_form(&change, &forged).await?.expect_status(403);
    let current = read(&mut c, &parent).await?;
    assert_eq!(current["version"], 2);
    assert_eq!(current["title"], "Attempt");
    app.close().await;
    Ok(())
}

#[test]
fn a_child_must_be_managed_and_versioned() -> Result<()> {
    #[derive(Model)]
    #[model(name = "packing.Unversioned", table = "packing_unversioned")]
    #[schema(fields(id, batch(create_only), title))]
    struct Unversioned {
        id: Key<Self>,
        #[column(on_delete = Restrict)]
        batch: UuidRef<Batch>,
        title: String,
    }
    impl Policy for Unversioned {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
    }
    let root = tempfile::tempdir()?;
    let desk = || Admin::<Batch>::at("/admin/batches/");
    let unmanaged = desk().inline("lines", Line::BATCH, Resource::<Line>::new().api(LINES), 1);
    let unversioned = desk().inline(
        "lines",
        Unversioned::BATCH,
        Resource::<Unversioned>::new().admin(Admin::at("/admin/lines/")),
        1,
    );
    for bad in [unmanaged, unversioned] {
        assert!(matches!(
            site(bad).project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[cfg(feature = "i18n")]
#[tokio::test]
async fn inline_fields_and_validation_use_the_child_resource_not_the_group_or_parent() -> Result<()>
{
    let child = Resource::<Line>::new()
        .name("packing.cartons")
        .admin(Admin::at("/admin/lines/").label("Cartons"))
        .with_schema(
            Schema::new().field(
                Line::TITLE,
                FieldOptions::new()
                    .help("Child help")
                    .choices(&[("box", "Child option")]),
            ),
        );
    let parent = Resource::<Batch>::new()
        .name("packing.batches")
        .api(BATCHES)
        .pages("/batches/")
        .admin(Admin::at("/admin/batches/"))
        .with_schema(
            Schema::new().field(
                Batch::TITLE,
                FieldOptions::new()
                    .help("Parent help")
                    .choices(&[("box", "Parent option")]),
            ),
        )
        .children("lines", Line::BATCH, child, ChildWrites::new().create());
    let locale = Locale::new("fr", "Français")
        .message("field.packing.batches.title", "Nom du lot")
        .message("help.packing.batches.title", "Aide du lot")
        .message("choice.packing.batches.title.box", "Option du lot")
        .message("error.packing.batches.title.invalid_value", "Lot invalide")
        .message("field.packing.cartons.title", "Nom du carton")
        .message("help.packing.cartons.title", "Aide du carton")
        .message("choice.packing.cartons.title.box", "Option du carton")
        .message(
            "error.packing.cartons.title.invalid_value",
            "Carton invalide",
        );
    let root = tempfile::tempdir()?;
    let project = App::new("Packing")
        .accounts(Accounts::username())
        .locale(locale)
        .mount(parent)
        .project(root.path())?;
    let keys = project.translation_report("fr")?;
    assert!(
        keys.iter()
            .any(|key| key.key == "field.packing.cartons.title" && key.locale == Some("fr"))
    );
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let user = app.auth()?.create_user("operator", &password).await?;
    app.auth()?
        .provision_staff(user.id, "packers", MANAGE)
        .await?;
    let mut client = login(&app, &password).await?;
    for path in ["/batches/new/?lang=fr", "/admin/batches/add/?lang=fr"] {
        let response = client.get(path).await?.expect_status(200);
        let (parent, child) = response.text()?.split_once(r#"id="inline-lines""#).unwrap();
        for prefix in ["Nom", "Aide", "Option"] {
            assert!(parent.contains(&format!("{prefix} du lot")));
            assert!(child.contains(&format!("{prefix} du carton")));
            assert!(!child.contains(&format!("{prefix} du lot")));
        }
    }

    let form = [("title", "box"), ("inline.lines.0.title", "bad")];
    let rejected = client
        .post_form("/admin/batches/add/?lang=fr", &form)
        .await?
        .expect_status(422);
    let html = rejected.text()?;
    // The inline control and the top-level summary must agree.
    assert_eq!(html.matches("Carton invalide").count(), 2);
    assert!(html.matches("Nom du carton").count() >= 2);
    assert!(!html.contains("Lot invalide"));
    assert!(html.contains(r##"href="#field-inline.lines.0.title""##));

    let payload = json!({"title":"box","lines":[{"title":"bad"}]});
    let problem = client
        .post_json("/api/batches/?lang=fr", payload)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(problem["errors"][0]["path"], json!(["lines", "0", "title"]));
    assert_eq!(problem["errors"][0]["message"], "Carton invalide");
    assert_eq!(read(&mut client, BATCHES).await?["items"], json!([]));
    app.close().await;
    Ok(())
}
