//! Two entrances share a table, while only one accepts an invitation.
use nuages::prelude::*;
use serde_json::{Value, json};

#[derive(Model)]
#[model(name="catalog.Post",table="catalog_post",audit=Required)]
#[schema(fields(id, title, series, editor_note, pin, featured, version))]
struct Post {
    id: Key<Self>,
    #[column(max_len = 20)]
    title: String,
    series: Option<String>,
    editor_note: Option<String>,
    pin: Option<String>,
    #[column(default = false)]
    featured: bool,
    #[column(private)]
    internal: Option<String>,
    version: Revision,
}

impl Policy for Post {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn can_admin(a: &Actor) -> bool {
        a.is_staff()
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, access| {
        if row.title == "locked" {
            access.hide(Self::EDITOR_NOTE);
        }
    });
}
fn rules() -> Schema<Post> {
    Schema::new()
        .computed_text("summary", "Series label", &["headline", "series"], |row| {
            let title = row["headline"].as_str()?;
            let series = row["series"].as_str()?;
            (title != "locked" && row.as_object()?.len() == 2)
                .then(|| format!("<{title}> {series}"))
        })
        // A missing or null source must skip even an unconditional result.
        .computed_text("has_note", "Editor note", &["notes"], |_| {
            Some("Present".into())
        })
        .field(
            Post::TITLE,
            FieldOptions::new()
                .alias("headline")
                .label("Headline")
                .max_len(8)
                .trim(),
        )
        .field(
            Post::SERIES,
            FieldOptions::new().create_only().required_on_create(),
        )
        .field(
            Post::EDITOR_NOTE,
            FieldOptions::new()
                .alias("notes")
                .multiline()
                .update_only()
                .required_on_update(),
        )
        .field(Post::PIN, FieldOptions::new().write_only())
        .field(Post::FEATURED, FieldOptions::new().alias("star"))
        .create_inputs(
            Form::new()
                .field(Input::text("invite").secret().required())
                .field(Input::text("repeat").confirms("invite"))
                .validate_with(|values| {
                    if values.text("invite")? != "accept"
                        || values.get("repeat").is_some()
                        || values.text("headline")?.trim() != values.text("headline")?
                    {
                        return Err(Error::field("invite", "invalid_value"));
                    }
                    Ok(())
                }),
        )
        .update_inputs(Form::new().field(Input::text("reason").required()))
}
fn posts() -> Resource<Post> {
    Resource::new()
        .name("posts")
        .api("/api/posts/")
        .pages("/posts/")
        .filter_by(Post::FEATURED)
}
fn app(resource: Resource<Post>) -> App {
    let app = App::new("Journal")
        .accounts(Accounts::username())
        .mount(resource);
    #[cfg(not(feature = "html"))]
    let app = app.api_only();
    app
}
fn property<'a>(object: &'a Value, name: &str) -> &'a Value {
    object["properties"]
        .get(name)
        .unwrap_or_else(|| panic!("missing {name} in {object}"))
}
#[test]
fn overrides_cannot_disclose_private_columns_or_reuse_input_names() -> Result<()> {
    let root = tempfile::tempdir()?;
    for name in [
        "id", "csrf", "version", "selected", "summary", "headline", "title", "internal", "invite",
        "reason",
    ] {
        let invalid = rules().computed_text(name, "Conflict", &["headline"], |_| None);
        assert!(
            matches!(
                app(posts().with_schema(invalid)).project(root.path()),
                Err(Error::Schema(_))
            ),
            "{name}"
        );
    }
    const INVALID_INPUTS: &[&[&str]] = &[
        &["title"],
        &["internal"],
        &["pin"],
        &["invite"],
        &["summary"],
        &["unknown"],
        &[],
        &["headline", "headline"],
    ];
    for &inputs in INVALID_INPUTS {
        let invalid = rules().computed_text("other", "Other", inputs, |_| None);
        assert!(
            matches!(
                app(posts().with_schema(invalid)).project(root.path()),
                Err(Error::Schema(_))
            ),
            "{inputs:?}"
        );
    }
    for invalid in [
        Schema::new().field(Post::INTERNAL, FieldOptions::new().alias("safe")),
        Schema::new().field(Post::ID, FieldOptions::new().alias("post_id")),
        Schema::new().field(Post::TITLE, FieldOptions::new().alias("version")),
        Schema::new().field(Post::TITLE, FieldOptions::new().alias("series")),
        Schema::new()
            .field(Post::TITLE, FieldOptions::new().alias("name"))
            .field(Post::PIN, FieldOptions::new().alias("name")),
        Schema::new().field(Post::TITLE, FieldOptions::new().update_only()),
        Schema::new().field(Post::TITLE, FieldOptions::new().max_len(21)),
        Schema::new()
            .field(Post::TITLE, FieldOptions::new().trim())
            .field(Post::TITLE, FieldOptions::new().max_len(5)),
        Schema::new().field(Post::FEATURED, FieldOptions::new().write_only()),
        Schema::new().create_inputs(Form::new().field(Input::text("internal"))),
        rules().update_inputs(Form::new()),
        Schema::new()
            .field(Post::TITLE, FieldOptions::new().alias("headline"))
            .create_inputs(Form::new().field(Input::text("headline"))),
    ] {
        assert!(matches!(
            app(posts().with_schema(invalid)).project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}
#[test]
fn a_confirmation_requires_its_aliased_target_only_on_the_selected_operation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let schema = Schema::new()
        .field(Post::PIN, FieldOptions::new().write_only().alias("code"))
        .update_inputs(Form::new().field(Input::text("repeat").confirms("code")));
    let spec = app(posts().with_schema(schema))
        .api_only()
        .project(root.path())?
        .describe();
    let create = &spec["paths"]["/api/posts/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    let item = &spec["paths"]["/api/posts/{id}/"];
    let update = &item["patch"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(property(create, "code")["type"], json!(["string", "null"]));
    assert!(
        !create["required"]
            .as_array()
            .unwrap()
            .contains(&json!("code"))
    );
    for name in ["code", "repeat"] {
        assert!(
            update["required"]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        );
        let field = property(update, name);
        assert_eq!(field["type"], "string");
        assert_eq!(field["minLength"], 1);
        assert_eq!(field["writeOnly"], true);
    }
    assert_eq!(update["minProperties"], 3);
    let output = &item["get"]["responses"]["200"]["content"]["application/json"]["schema"];
    assert!(output["properties"].get("code").is_none());
    Ok(())
}

#[tokio::test]
async fn aliases_and_operation_only_inputs_follow_the_same_policy_on_every_surface() -> Result<()> {
    let root = tempfile::tempdir()?;
    let raw = app(posts()).project(root.path())?;
    raw.migrations().make()?;
    let project = app(posts().with_schema(rules())).project(root.path())?;
    assert!(project.migrations().make()?.is_none());
    let spec = project.describe();
    let collection = &spec["paths"]["/api/posts/"];
    let item = &spec["paths"]["/api/posts/{id}/"];
    let create = &collection["post"]["requestBody"]["content"]["application/json"]["schema"];
    let update = &item["patch"]["requestBody"]["content"]["application/json"]["schema"];
    let result = &item["get"]["responses"]["200"]["content"]["application/json"]["schema"];
    for schema in [create, update] {
        let rule = property(schema, "headline");
        let standard = jsonschema::draft202012::new(rule).unwrap();
        assert!(standard.is_valid(&json!(" 12345678 ")));
        assert!(!standard.is_valid(&json!("123456789")));
        assert!(!standard.is_valid(&json!("\u{3000}")));
        assert_eq!(rule["else"]["maxLength"], 8);
    }
    assert_eq!(property(result, "headline")["maxLength"], 20);
    assert_eq!(
        property(result, "summary"),
        &json!({"type":"string","readOnly":true,"title":"Series label"})
    );
    for input in [create, update] {
        assert!(input["properties"].get("summary").is_none());
    }
    assert_eq!(property(create, "headline")["x-trim"], true);
    assert_eq!(property(create, "repeat")["x-confirms"], "invite");
    assert_eq!(property(update, "pin")["writeOnly"], true);
    for name in ["headline", "series", "invite", "repeat"] {
        assert!(
            create["required"]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        );
    }
    for name in ["notes", "reason", "version"] {
        assert!(
            update["required"]
                .as_array()
                .unwrap()
                .contains(&json!(name))
        );
    }
    assert_eq!(update["minProperties"], 3);
    for (object, keys) in [
        (
            result,
            &["pin", "invite", "title", "reason", "internal"][..],
        ),
        (update, &["series", "invite", "title", "repeat"]),
        (create, &["notes", "reason", "title", "editor_note"]),
    ] {
        for name in keys {
            assert!(object["properties"].get(*name).is_none());
        }
    }
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("editor", &password).await?;
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":"editor","password":password}),
    )
    .await?
    .expect_status(200);
    let base = "/api/posts/";
    let data = json!({"headline":"  Hello  ","series":"first","pin":"hidden","invite":"accept","repeat":"accept"});
    for key in ["title", "internal", "notes", "reason", "summary"] {
        let mut mixed = data.clone();
        mixed[key] = json!("untrusted");
        c.post_json(base, mixed).await?.expect_status(403);
    }
    let mut too_long = data.clone();
    too_long["headline"] = json!("012345678");
    let invalid = c
        .post_json(base, too_long)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(invalid["errors"][0]["path"], json!(["headline"]));
    let mut wrong = data.clone();
    wrong["repeat"] = json!("different");
    c.post_json(base, wrong).await?.expect_status(422);
    assert_eq!(c.get(base).await?.json()?["items"], json!([]));
    let post = c.post_json(base, data).await?.expect_status(201).json()?;
    assert_eq!(
        post,
        json!({"id":"1","headline":"Hello","series":"first","notes":null,"star":false,"version":1,
            "summary":"<Hello> first"})
    );
    let url = "/api/posts/1/";
    c.patch_json(
        url,
        json!({"version":1,"notes":"valid","reason":"valid","summary":"injected"}),
    )
    .await?
    .expect_status(403);
    #[cfg(feature = "html")]
    for path in ["/posts/", "/posts/1/"] {
        let response = c.get(path).await?.expect_status(200);
        let html = response.text()?;
        assert!(html.contains("Series label") && html.contains("&lt;Hello&gt; first"));
        assert!(!html.contains("<Hello> first"));
    }
    c.patch_json(
        url,
        json!({"headline":"denied","version":1,"notes":"x","reason":"y","invite":"accept"}),
    )
    .await?
    .expect_status(403);
    c.patch_json(
        url,
        json!({"headline":"denied","version":1,"notes":"x","series":"new","reason":"y"}),
    )
    .await?
    .expect_status(403);
    c.patch_json(url, json!({"headline":"denied","version":1,"reason":"y"}))
        .await?
        .expect_status(422);
    assert_eq!(c.get(url).await?.json()?, post);
    let changed=c.patch_json(url,json!({"headline":" locked ","version":1,"notes":"keep private","reason":"revise","star":true})).await?.expect_status(200).json()?;
    assert_eq!(
        changed,
        json!({"id":"1","headline":"locked","series":"first","star":true,"version":2})
    );
    c.patch_json(url, json!({"version":2,"notes":"cannot","reason":"no"}))
        .await?
        .expect_status(403);
    assert_eq!(
        c.get("/api/posts/?star=true").await?.json()?["items"],
        json!([changed])
    );
    c.get("/api/posts/?featured=true").await?.expect_status(400);
    c.patch_json(
        url,
        json!({"version":2,"headline":"unlocked","reason":"no"}),
    )
    .await?
    .expect_status(403);
    let log = app.audit("posts", 1).await?;
    assert_eq!(log.len(), 2);
    assert_eq!(log[1].fields, ["title", "editor_note", "featured"]);
    #[cfg(feature = "html")]
    {
        let html = c.get("/posts/new/").await?.expect_status(200);
        assert!(html.text()?.contains("name=\"headline\""));
        assert!(!html.text()?.contains("name=\"summary\""));
        assert!(!html.text()?.contains("name=\"notes\""));
        let invalid = c
            .post_form(
                "/posts/new/",
                &[
                    ("headline", " Valid "),
                    ("series", "x"),
                    ("pin", "do-not-echo"),
                    ("invite", "never-render"),
                    ("repeat", "different-private"),
                ],
            )
            .await?
            .expect_status(422);
        for secret in ["do-not-echo", "never-render", "different-private"] {
            assert!(!invalid.text()?.contains(secret));
        }
        c.post_form(
            "/posts/new/",
            &[
                ("headline", " Second "),
                ("series", "x"),
                ("invite", "accept"),
                ("repeat", "accept"),
            ],
        )
        .await?
        .expect_status(303);
        let form = c.get("/posts/2/edit/").await?.expect_status(200);
        for name in ["notes", "notes:blank", "headline", "reason"] {
            assert!(form.text()?.contains(&format!("name=\"{name}\"")));
        }
        assert!(!form.text()?.contains("name=\"invite\""));
        c.post_form(
            "/posts/2/edit/",
            &[
                ("headline", "Second"),
                ("notes", ""),
                ("notes:blank", "empty"),
                ("reason", "review"),
                ("version", "1"),
            ],
        )
        .await?
        .expect_status(303);
        assert_eq!(c.get("/api/posts/2/").await?.json()?["notes"], "");
    }
    app.close().await;
    Ok(())
}

#[derive(Model)]
#[model(name = "catalog.Draft", table = "catalog_draft")]
struct Draft {
    id: Key<Self>,
    label: String,
}

#[test]
fn write_views_require_a_unique_writable_operation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let write = |view: WriteView<Post>| view.save();
    for bad in [
        posts().on_create(write).on_create(write),
        posts().on_update(write).on_update(write),
        posts().read_only().on_create(write),
        posts().notify_on_update().read_only(),
    ] {
        assert!(matches!(
            app(bad).project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn the_same_write_view_guards_json_and_admin_and_rolls_back_an_abandoned_save() -> Result<()>
{
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let entered = Arc::new(AtomicUsize::new(0));
    let committed = Arc::new(AtomicUsize::new(0));
    let calls = entered.clone();
    let finished = committed.clone();
    let handler = move |mut view: WriteView<Post>| {
        let calls = calls.clone();
        let finished = finished.clone();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            assert!(view.actor().is_staff());
            assert!(view.input().get("repeat").is_none());
            assert!(view.input().get("version").is_none());
            assert!(view.input().get("title").is_none());
            assert!(view.input().get("internal").is_none());
            for name in ["title", "pin", "internal", "series", "reason", "version"] {
                assert!(view.previous().get(name).is_none());
            }
            assert!(matches!(
                view.one::<Post>(&QuerySet::new(Filter::all())).await,
                Err(Error::Forbidden)
            ));
            let headline = view.input().text("headline")?.to_owned();
            if view.id().is_none() {
                assert!(view.expected().is_none());
                assert!(view.previous().get("headline").is_none());
                assert_eq!(view.input().text("invite")?, "accept");
            } else {
                assert_eq!(view.expected().unwrap().get(), 1);
                assert_eq!(view.previous().text("headline")?, "First");
                assert_eq!(view.previous().get("notes"), Some(&Value::Null));
                assert_eq!(view.input().text("reason")?, "revise");
            }
            // App::commands enables ordinary model calls in this request.
            // Inside the override they would use an independent transaction.
            assert!(matches!(Draft::count().await, Err(Error::Schema(_))));
            let draft = view
                .insert(vec![Draft::LABEL.set(headline.clone())])
                .await?;
            assert_eq!(
                view.one(&Draft::filter(|d| d.id.eq(draft.id))).await?.label,
                headline
            );
            view.after_commit(move || {
                finished.fetch_add(1, Ordering::SeqCst);
            })?;
            let saved = view.save().await?;
            if headline == "rollback" {
                return Err(Error::field("headline", "invalid_value"));
            }
            Ok(saved)
        }
    };
    let entries = posts()
        .with_schema(rules())
        .on_create(handler.clone())
        .on_update(handler)
        .notify_on_create()
        .notify_on_update()
        .admin(Admin::at("/admin/posts/"));
    let root = tempfile::tempdir()?;
    let project = app(entries)
        .commands()
        .model::<Draft>()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let site = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let editor = site.auth()?.create_user("editor", &password).await?;
    site.auth()?.set_staff(editor.id, true).await?;
    let mut c = site.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":"editor","password":password}),
    )
    .await?
    .expect_status(200);
    let base = "/api/posts/";
    let data =
        json!({"headline":" rollback ","series":"first","invite":"accept","repeat":"accept"});
    let mut forbidden = data.clone();
    forbidden["internal"] = true.into();
    c.post_json(base, forbidden).await?.expect_status(403);
    assert_eq!(entered.load(Ordering::SeqCst), 0);
    c.post_json(base, data.clone()).await?.expect_status(422);
    assert_eq!(entered.load(Ordering::SeqCst), 1);
    assert_eq!(committed.load(Ordering::SeqCst), 0);
    let jobs = site.jobs().unwrap();
    assert!(!jobs.deliver_one().await?);
    assert_eq!(c.get(base).await?.json()?["items"], json!([]));
    let mut valid = data;
    valid["headline"] = json!(" First ");
    let made = c.post_json(base, valid).await?.expect_status(201).json()?;
    assert_eq!(made["headline"], "First");
    let url = "/api/posts/1/";
    let patch =
        json!({"version":1,"headline":"rollback","notes":"Ready","reason":"revise","pin":"trial"});
    c.patch_json(url, patch.clone()).await?.expect_status(422);
    assert_eq!(c.get(url).await?.json()?, made);
    assert_eq!(site.audit("posts", 1).await?.len(), 1);
    assert_eq!(committed.load(Ordering::SeqCst), 1);
    #[cfg(feature = "html")]
    {
        c.post_form(
            "/admin/posts/1/change/",
            &[
                ("version", "1"),
                ("headline", "Ready"),
                ("notes", "Ready"),
                ("reason", "revise"),
                ("invite", "x"),
            ],
        )
        .await?
        .expect_status(403);
        c.post_form(
            "/admin/posts/1/change/",
            &[
                ("version", "1"),
                ("headline", "Ready"),
                ("notes", "Ready"),
                ("reason", "revise"),
            ],
        )
        .await?
        .expect_status(303);
    }
    #[cfg(not(feature = "html"))]
    {
        c.patch_json(
            url,
            json!({"version":1,"headline":"Ready","notes":"Ready","reason":"revise"}),
        )
        .await?
        .expect_status(200);
    }
    c.patch_json(url, patch).await?.expect_status(409);
    assert_eq!(entered.load(Ordering::SeqCst), 4);
    assert_eq!(committed.load(Ordering::SeqCst), 2);
    let history = site.audit("posts", 1).await?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].fields, ["title", "editor_note"]);
    assert_eq!(history[1].version, Some(2));
    let mut tx = site.transaction().await?;
    let rows = tx
        .all(&QuerySet::new(Filter::all()).order_by_expr(Draft::ID.asc()))
        .await?;
    assert_eq!(
        rows.iter().map(|v| v.label.as_str()).collect::<Vec<_>>(),
        ["First", "Ready"]
    );
    tx.rollback().await?;
    while jobs.deliver_one().await? {}
    let notices = jobs.notifications().await?;
    assert_eq!(notices.len(), 2);
    assert_eq!(notices[0].action, "create");
    assert_eq!(notices[1].action, "edit");
    site.close().await;
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn data_named_like_controls_cannot_change_links_or_disclose_admin_cells() -> Result<()> {
    let schema = || {
        Schema::new()
            .field(Post::TITLE, FieldOptions::new().alias("cover"))
            .field(Post::SERIES, FieldOptions::new().alias("edit_url"))
            .field(Post::EDITOR_NOTE, FieldOptions::new().alias("delete_url"))
            .field(Post::PIN, FieldOptions::new().alias("action_url"))
            .field(Post::FEATURED, FieldOptions::new().alias("selectable"))
            .computed_text("detail_url", "Other link", &["cover"], |_| {
                Some("/other/".into())
            })
            .computed_text("cover_delete_url", "Other cover", &["cover"], |_| {
                Some("/remove/".into())
            })
    };
    let direct = Resource::<Post>::new()
        .name("public.books")
        .api("/api/books/")
        .pages("/books/")
        .with_schema(schema())
        .admin(
            Admin::at("/staff/books/")
                .column(Post::TITLE)
                .list_template("shelf.html"),
        );
    let custom = Resource::<Post>::new()
        .name("library.issues")
        .pages("/issues/")
        .with_schema(schema())
        .detail_template("issue.html");
    let dir = tempfile::tempdir()?;
    let site = App::new("Library").accounts(Accounts::username()).mount(direct).mount(custom)
        .template("issue.html", r#"{{ record.cover }}|{{ record.edit_url }}|{{ "present" if record.delete_url is defined else "-" }}|{{ links.detail|local_url }}|{{ "present" if links.edit is defined else "-" }}|{{ actions|length }}|{{ "present" if media.cover is defined else "-" }}|{{ record.detail_url }}|{{ record.cover_delete_url }}|{{ "present" if links.cover_delete is defined else "-" }}"#)
        .template("shelf.html", r#"{% for row in records %}{{ row.record.cover }}|{{ "present" if row.record.edit_url is defined else "-" }}|{{ row.fields|length }}|{{ row.links.detail|local_url }}|{{ "present" if row.record.detail_url is defined else "-" }}|{{ "present" if row.selectable is defined else "-" }}|{{ row.key }}{% endfor %}"#)
        .project(dir.path())?;
    site.migrations().make()?;
    site.migration_command("apply").await?;
    let app = site.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let user = app.auth()?.create_user("editor", &password).await?;
    app.auth()?.set_staff(user.id, true).await?;
    let mut staff = app.client();
    staff
        .post_json(
            "/api/auth/login/",
            json!({"username":"editor","password":password}),
        )
        .await?
        .expect_status(200);
    let saved = staff.post_json("/api/books/",json!({
        "cover":"locked","edit_url":"/replace/","delete_url":"invisible","action_url":"/action/","selectable":true
    })).await?.expect_status(201).json()?;
    assert_eq!(saved["cover"], "locked");
    assert_eq!(saved["detail_url"], "/other/");
    assert_eq!(saved["edit_url"], "/replace/");
    assert!(saved.get("delete_url").is_none());

    let mut guest = app.client();
    let normalized = |html: &str| html.replace("&#x2f;", "/");
    let custom = guest.get("/issues/1/").await?.expect_status(200);
    assert_eq!(
        normalized(custom.text()?),
        "locked|/replace/|-|/issues/1/|-|0|-|/other/|/remove/|-"
    );
    let desk = staff.get("/staff/books/").await?.expect_status(200);
    assert_eq!(normalized(desk.text()?), "locked|-|1|/staff/books/1/|-|-|1");
    for path in ["/books/", "/books/1/"] {
        let page = guest.get(path).await?.expect_status(200);
        let html = normalized(page.text()?);
        assert!(html.contains("locked") && !html.contains("invisible"));
        for target in ["/replace/", "/other/", "/action/", "/remove/"] {
            assert!(html.contains(target));
            for attribute in ["href", "src", "action"] {
                assert!(!html.contains(&format!(r#"{attribute}="{target}""#)));
            }
        }
        if path == "/books/" {
            assert!(html.contains(r#"href="/books/1/""#));
        }
    }
    let detail = staff.get("/books/1/").await?.expect_status(200);
    assert!(normalized(detail.text()?).contains(r#"href="/books/1/edit/""#));
    app.close().await;
    Ok(())
}
