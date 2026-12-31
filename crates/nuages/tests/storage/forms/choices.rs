use nuages::prelude::*;
use serde_json::json;

#[derive(Debug, PartialEq, ModelField)]
#[model_field(trim, email)]
struct Mailbox(String);

#[derive(Debug, PartialEq, ModelField)]
#[model_field(slug)]
struct Slug(String);

#[derive(Debug, PartialEq, ModelField)]
enum Stage {
    #[model_field(value = "draft", label = "Draft entry")]
    Draft,
    #[model_field(value = "in-print", label = "Published issue")]
    Published,
}

#[derive(Model)]
#[model(name = "news.Issue", table = "news_issue")]
#[schema(fields(id, route, contact, stage, next))]
struct Issue {
    id: Key<Self>,
    #[column(unique, max_len = 36)]
    route: Slug,
    contact: Mailbox,
    #[column(default = "draft", max_len = 16)]
    stage: Stage,
    next: Option<Stage>,
}

impl Policy for Issue {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(Actor::is_staff) {
            Filter::all()
        } else {
            Filter::none()
        }
    }

    fn can_create(actor: &Actor) -> bool {
        actor.is_staff()
    }
}

#[test]
fn wire_choices_and_labels_come_from_the_same_enum() -> Result<()> {
    let form = Form::new()
        .field(Input::for_create(Issue::ROUTE))
        .field(Input::for_create(Issue::CONTACT))
        .field(Input::for_create(Issue::STAGE))
        .field(Input::for_create(Issue::NEXT));
    let schema = form.schema()?;
    let fields = &schema["properties"];
    assert_eq!(fields["route"]["pattern"], "^[A-Za-z0-9_-]+$");
    assert_eq!(fields["contact"]["else"]["format"], "email");
    assert_eq!(fields["stage"]["enum"], json!(["draft", "in-print"]));
    assert_eq!(fields["next"]["enum"], json!(["draft", "in-print", null]));
    let clear = Form::new().field(Input::for_update(Issue::NEXT).empty_as_null());
    let spec = clear.schema()?;
    let choice = &spec["properties"]["next"];
    assert_eq!(choice["enum"], json!(["draft", "in-print", null, ""]));
    assert!(
        clear
            .json(br#"{"next":""}"#)?
            .get("next")
            .unwrap()
            .is_null()
    );
    let json =
        br#"{"route":"news_4","contact":" A+alerts@example.org ","stage":"in-print","next":null}"#;
    let encoded = b"route=news_4&contact=+A%2Balerts%40example.org+&stage=in-print&next=";
    for record in [form.json(json)?, form.encoded(encoded)?] {
        assert_eq!(record.text("contact")?, "A+alerts@example.org");
        assert_eq!(record.text("stage")?, "in-print");
        assert!(record.get("next").unwrap().is_null());
    }
    for bad in [
        r#"{"route":"news/4","contact":"news@example.org"}"#,
        r#"{"route":"news","contact":"bad@example"}"#,
        r#"{"route":"news","contact":"news@example.org","stage":"Published"}"#,
    ] {
        assert!(matches!(
            form.json(bad.as_bytes()),
            Err(Error::Validation(_))
        ));
    }
    let permitted =
        Form::new().field(Input::for_create(Issue::STAGE).choices(&[("draft", "Draft only")]));
    assert!(permitted.encoded(b"stage=in-print").is_err());
    assert!(
        Form::new()
            .field(Input::for_create(Issue::STAGE).choices(&[("other", "Other")]))
            .schema()
            .is_err()
    );
    let custom = Form::new()
        .field(Input::email("author").required())
        .field(Input::slug("slug").required());
    assert!(
        custom
            .encoded(b"author=info%40example.org&slug=open-source")
            .is_ok()
    );
    assert!(custom.encoded(b"author=info&slug=open-source").is_err());
    assert!(
        custom
            .encoded(b"author=info%40example.org&slug=..")
            .is_err()
    );
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn choice_fields_drive_editor_api_and_storage_validation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = App::new("News")
        .accounts(Accounts::username())
        .resource(Resource::<Issue>::new().api("/issues/"));
    #[cfg(feature = "html")]
    let app = app.admin(|site| {
        site.register::<Issue>();
    });
    let project = app.project(root.path())?;
    let api = project.describe();
    let post = &api["paths"]["/issues/"]["post"];
    let input = &post["requestBody"]["content"]["application/json"]["schema"]["properties"];
    assert_eq!(input["stage"]["enum"], json!(["draft", "in-print"]));
    assert_eq!(input["stage"]["default"], "draft");
    assert_eq!(input["contact"]["else"]["format"], "email");
    let output = &post["responses"]["201"]["content"]["application/json"]["schema"]["properties"];
    assert_eq!(output["stage"]["enum"], json!(["draft", "in-print"]));
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let user = app.test_user("writer").await?;
    app.auth()?.set_staff(user.id(), true).await?;
    #[cfg(feature = "html")]
    app.auth()?
        .set_model_permissions::<Issue>(user.id(), &Permission::ALL)
        .await?;
    let mut client = user.login().await?;
    client
        .post_json(
            "/issues/",
            json!({"route":"bad","contact":"person@example.org","stage":"other"}),
        )
        .await?
        .expect_status(422);
    let item = client
        .post_json(
            "/issues/",
            json!({"route":"release_1","contact":" Sales@example.org "}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(item["stage"], "draft");
    assert_eq!(item["contact"], "Sales@example.org");
    let stored = app
        .scope(Issue::filter(|i| i.stage.eq(Stage::Draft)).one())
        .await?;
    assert_eq!(stored.route.0, "release_1");
    assert!(
        app.scope(Issue::update(
            stored.id,
            None,
            [Issue::STAGE.storage().set("unknown".into())]
        ))
        .await
        .is_err()
    );
    assert!(
        app.scope(Issue::update(
            stored.id,
            None,
            [Issue::CONTACT.set(Mailbox("bad".into()))]
        ))
        .await
        .is_err()
    );
    assert!(
        app.scope(Issue::update(
            stored.id,
            None,
            [Issue::ROUTE.set(Slug("../".into()))]
        ))
        .await
        .is_err()
    );
    #[cfg(feature = "html")]
    {
        let form = client
            .get("/admin/news/issue/add/")
            .await?
            .expect_status(200);
        let html = form.text()?;
        assert!(html.contains("<select") && html.contains("Published issue"));
        client
            .post_form(
                "/admin/news/issue/add/",
                &[
                    ("route", "release-2"),
                    ("contact", "press@example.org"),
                    ("stage", "in-print"),
                ],
            )
            .await?
            .expect_status(303);
        assert_eq!(
            app.scope(Issue::filter(|i| i.stage.eq(Stage::Published)).count())
                .await?,
            1
        );
    }
    app.close().await;
    Ok(())
}

#[test]
fn every_choice_must_fit_and_defaults_must_already_be_canonical() -> Result<()> {
    #[derive(Model)]
    #[model(name = "news.Short", table = "news_short")]
    struct Short {
        id: Key<Self>,
        #[column(max_len = 6)]
        stage: Stage,
    }
    #[derive(Model)]
    #[model(name = "news.Invalid", table = "news_invalid")]
    struct Invalid {
        id: Key<Self>,
        #[column(default = "hidden")]
        stage: Stage,
    }
    let dir = tempfile::tempdir()?;
    for app in [
        App::new("Short").model::<Short>(),
        App::new("Invalid").model::<Invalid>(),
    ] {
        assert!(matches!(
            app.project(dir.path())
                .and_then(|p| p.migrations().preview()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[cfg(all(feature = "sqlite", feature = "html"))]
#[tokio::test]
async fn omitted_enum_inputs_keep_choices_without_exposing_stored_or_secret_values() -> Result<()> {
    #[derive(Model)]
    #[model(name = "news.Intake", table = "news_intake")]
    #[schema(fields(id, title, omit, again, masked(write_only)))]
    struct Intake {
        id: Key<Self>,
        #[column(max_len = 8)]
        title: String,
        omit: Stage,
        again: Stage,
        masked: Stage,
    }
    impl Policy for Intake {
        const STAFF_PERMISSIONS: bool = true;
    }
    let app = App::new("News")
        .accounts(Accounts::username())
        .mount(
            Resource::<Intake>::new()
                .name("news.intakes")
                .api("/intakes/")
                .default_admin()
                .with_schema(
                    Schema::new()
                        .field(Intake::OMIT, FieldOptions::new().omit_from_response())
                        .field(Intake::AGAIN, FieldOptions::new().redisplay_input())
                        .field(Intake::MASKED, FieldOptions::new().redisplay_input()),
                ),
        )
        .test()
        .await?;
    let mut staff = app.staff::<Intake>("operator", &Permission::ALL).await?;
    let form = staff.get("/admin/intakes/add/").await?.expect_status(200);
    assert_eq!(form.text()?.matches("<select ").count(), 2);
    assert!(form.text()?.contains("type=\"password\""));
    let invalid = staff
        .post_form(
            "/admin/intakes/add/",
            &[
                ("title", "too long for title"),
                ("omit", "in-print"),
                ("again", "in-print"),
                ("masked", "in-print"),
            ],
        )
        .await?
        .expect_status(422);
    assert_eq!(
        invalid
            .text()?
            .matches("value=\"in-print\" selected")
            .count(),
        1
    );
    let saved = staff
        .post_json(
            "/intakes/",
            json!({
                "title":"Paper", "omit":"in-print","again":"in-print","masked":"in-print"
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(saved, json!({"id":"1","title":"Paper"}));
    let edit = staff
        .get("/admin/intakes/1/change/")
        .await?
        .expect_status(200);
    assert!(!edit.text()?.contains("value=\"in-print\" selected"));
    app.close().await?;
    Ok(())
}
