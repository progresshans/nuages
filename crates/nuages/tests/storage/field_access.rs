//! Reading a public field does not imply being allowed to assign it.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name="desk.Story",table="desk_story",audit=Required)]
#[schema(fields(id, title, desk, featured, version))]
struct Story {
    id: Key<Self>,
    title: String,
    desk: Option<String>,
    #[column(default = false)]
    featured: bool,
    version: Revision,
}

impl Policy for Story {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn fields(actor: Option<&Actor>) -> FieldAccess<Self> {
        let mut mask = FieldAccess::schema();
        if !actor.is_some_and(Actor::is_staff) {
            mask.read_only(Self::FEATURED);
            mask.deny_create(Self::DESK);
        }
        mask
    }
    const FIELD_MASKS: &'static [FieldMask<Self>] =
        &[Self::TITLE.hide_if(|row, _| row.desk.as_deref() == Some("Protected"))];
    const ROW_ACCESS: Option<RowAccess<Self>> = Some(|row, _, mask| {
        // Replacing the ordinary row mask must not undo field-specific or
        // actor restrictions.
        *mask = FieldAccess::schema();
        if row.featured {
            mask.deny_update(Self::DESK);
        }
        if row.desk.as_deref() == Some("Protected") {
            mask.hide(Self::FEATURED);
        }
    });
    fn can_create(_: &Actor) -> bool {
        true
    }
    fn allows(&self, _: &Actor, action: Action) -> bool {
        action == Action::Edit
    }
    fn can_admin(a: &Actor) -> bool {
        a.is_staff()
    }
}

#[tokio::test]
async fn readers_keep_the_value_but_cannot_assign_it_through_a_stale_form_or_api() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let resource = Resource::<Story>::new()
        .pages("/stories/")
        .admin(Admin::at("/admin/stories/"))
        .api("/api/stories/")
        .with_schema(Schema::new().field(Story::FEATURED, FieldOptions::new().alias("front")))
        .on_update(|v| v.save());
    let site = App::new("News")
        .accounts(Accounts::username())
        .mount(resource);
    #[cfg(not(feature = "html"))]
    let site = site.api_only();
    let project = site.project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("reporter", &password).await?;
    let chief = app.auth()?.create_user("chief", &password).await?;
    app.auth()?.set_staff(chief.id, true).await?;
    let mut reporter = app.client();
    let mut editor = app.client();
    for (client, user) in [(&mut reporter, "reporter"), (&mut editor, "chief")] {
        client
            .post_json(
                "/api/auth/login/",
                json!({"username":user,"password":password}),
            )
            .await?
            .expect_status(200);
    }
    let path = "/api/stories/1/";
    for payload in [
        json!({"title":"one","desk":"Culture"}),
        json!({"title":"one","front":false}),
    ] {
        reporter
            .post_json("/api/stories/", payload)
            .await?
            .expect_status(403);
    }
    reporter
        .post_json("/api/stories/", json!({"title":"one"}))
        .await?
        .expect_status(201);
    reporter
        .patch_json(path, json!({"version":1,"desk":"Culture"}))
        .await?
        .expect_status(200);
    #[cfg(feature = "html")]
    {
        let form = reporter.get("/stories/1/edit/").await?.expect_status(200);
        assert!(form.text()?.contains("name=\"desk\""));
        assert!(!form.text()?.contains("name=\"front\""));
    }
    editor
        .patch_json(path, json!({"version":2,"front":true}))
        .await?
        .expect_status(200);
    // The actor mask and the newly locked row mask must both apply.
    for key in ["front", "desk"] {
        let mut mixed = json!({"title":"changed","version":3});
        mixed[key] = if key == "desk" {
            json!("News")
        } else {
            json!(false)
        };
        reporter.patch_json(path, mixed).await?.expect_status(403);
    }
    #[cfg(feature = "html")]
    {
        for (client, route) in [
            (&mut reporter, "/stories/1/edit/"),
            (&mut editor, "/admin/stories/1/change/"),
        ] {
            let form = client.get(route).await?.expect_status(200);
            assert!(!form.text()?.contains("name=\"desk\""));
            client
                .post_form(
                    route,
                    &[("version", "3"), ("title", "changed"), ("desk", "News")],
                )
                .await?
                .expect_status(403);
        }
    }
    let visible = reporter.get(path).await?.expect_status(200).json()?;
    assert_eq!(
        visible,
        json!({"id":"1","title":"one","desk":"Culture","front":true,"version":3})
    );
    reporter
        .patch_json(path, json!({"title":"permitted","version":3}))
        .await?
        .expect_status(200);
    let audit = app.audit(Story::NAME, 1).await?;
    assert_eq!(audit.len(), 4);
    assert_eq!(audit[3].fields, ["title"]);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn search_and_boolean_filters_never_match_a_hidden_value_even_at_page_boundaries()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let resource = Resource::<Story>::new()
        .pages("/stories/")
        .admin(Admin::at("/desk/"))
        .api("/api/stories/")
        .search(Story::TITLE)
        .filter_by(Story::FEATURED)
        .order_by_expr(Story::ID.asc())
        .page_size(1)
        .with_schema(Schema::new().field(Story::FEATURED, FieldOptions::new().alias("front")));
    let app = App::new("News")
        .accounts(Accounts::username())
        .mount(resource);
    #[cfg(not(feature = "html"))]
    let app = app.api_only();
    let project = app.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let editor = app.auth()?.create_user("editor", &password).await?;
    app.auth()?.set_staff(editor.id, true).await?;
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"editor","password":password}),
        )
        .await?
        .expect_status(200);
    let base = "/api/stories/";
    // Several hidden matches precede, separate and follow the public rows.
    for (title, desk, front) in [
        ("Event private", "Protected", true),
        ("Event one", "News", true),
        ("Event private", "Protected", false),
        ("Event private", "Protected", true),
        ("Event two", "News", true),
        ("Event private", "Protected", true),
    ] {
        client
            .post_json(base, json!({"title":title,"desk":desk,"front":front}))
            .await?
            .expect_status(201);
    }
    let first = client.get(base).await?.expect_status(200).json()?;
    assert_eq!(
        first["items"][0],
        json!({"id":"1","desk":"Protected","version":1})
    );
    client
        .patch_json("/api/stories/1/", json!({"version":1,"title":"replace"}))
        .await?
        .expect_status(403);
    for needle in ["q=private", "front=false", "q=private&front=true"] {
        let page = client
            .get(&format!("{base}?{needle}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(page, json!({"page":1,"items":[],"has_next":false}));
    }
    for needle in ["q=Event", "front=true", "q=Event&front=true"] {
        for (number, id, next) in [(1, "2", true), (2, "5", false)] {
            let page = client
                .get(&format!("{base}?{needle}&page={number}"))
                .await?
                .expect_status(200)
                .json()?;
            assert_eq!(page["items"][0]["id"], id);
            assert_eq!(page["has_next"], next);
        }
    }
    #[cfg(feature = "html")]
    for base in ["/stories/", "/desk/"] {
        let html = client
            .get(&format!("{base}?front=true&page=2"))
            .await?
            .expect_status(200);
        assert!(html.text()?.contains("Event two"));
        assert!(!html.text()?.contains("Protected"));
    }
    app.close().await;
    Ok(())
}
