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
    fn restrict(&self, _: Option<&Actor>, mask: &mut FieldAccess<Self>) {
        if self.featured {
            mask.deny_update(Self::DESK);
        }
    }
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
