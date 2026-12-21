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
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
    fn restrict(&self, _: Option<&Actor>, access: &mut FieldAccess<Self>) {
        if self.title == "locked" {
            access.hide(Self::EDITOR_NOTE);
        }
    }
}
fn rules() -> Schema<Post> {
    Schema::new()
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
    assert_eq!(property(create, "headline")["maxLength"], 8);
    assert_eq!(property(result, "headline")["maxLength"], 20);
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
    for key in ["title", "internal", "notes", "reason"] {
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
        json!({"id":"1","headline":"Hello","series":"first","notes":null,"star":false,"version":1})
    );
    let url = "/api/posts/1/";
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
