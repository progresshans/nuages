//! An independent confirmation form with one set of fields for both transports.
#[cfg(feature = "sqlite")]
mod bounded;
mod choices;
mod contracts;
mod fields;
#[cfg(feature = "sqlite")]
mod file_paths;
mod formset;
mod guest;
mod model_text;
#[cfg(feature = "sqlite")]
mod periods;
mod url;

#[cfg(feature = "sqlite")]
mod builtin;

use nuages::prelude::*;
use serde_json::{Value, json};

fn booking() -> Form {
    Form::new()
        .field(
            Input::text("guest")
                .label("Guest name")
                .trim()
                .max_len(10)
                .required(),
        )
        .field(Input::integer("count").min(1).required())
        .field(Input::boolean("attending").required())
        .field(Input::text("entry").secret())
        .field(Input::text("verify").confirms("entry"))
        .validate_with(|v| {
            if !v.boolean("attending")? && v.integer("count")? > 1 {
                return Err(Error::field("count", "invalid_value"));
            }
            Ok(())
        })
}

#[test]
fn standalone_fields_and_confirmations_share_types_without_a_model() -> Result<()> {
    let form = booking();
    let encoded = form.encoded(b"guest=+Jo+&count=2&attending=1&entry=+x&verify=+x")?;
    let body = br#"{"guest":" Jo ","count":"2","attending":true,"entry":" x","verify":" x"}"#;
    let api = form.json(body)?;
    for v in [encoded, api] {
        assert_eq!(v.text("guest")?, "Jo");
        assert_eq!(v.integer("count")?, 2);
        assert!(v.boolean("attending")?);
        assert_eq!(v.text("entry")?, " x");
        assert!(v.get("verify").is_none());
    }
    for payload in [
        "guest=Joe&count=1&attending=1&entry=+x&verify=x",
        "guest=Joe&count=2&attending=0&entry=y&verify=y",
        "guest=Joe&count=2&attending=1&entry=y&verify=y&owner=me",
        "guest=Joe&count=2&count=3&attending=1&entry=y&verify=y",
    ] {
        assert!(form.encoded(payload.as_bytes()).is_err());
    }
    let optional = Form::new()
        .field(Input::integer("count"))
        .field(Input::text("middle"))
        .field(Input::text("extra").trim())
        .field(Input::date("day"))
        .field(Input::integer("answered").nullable());
    let omitted = optional.encoded(b"count=&middle=&extra=+&day=&answered=")?;
    for name in ["count", "middle", "extra", "day"] {
        assert!(omitted.get(name).is_none());
    }
    assert_eq!(omitted.get("answered"), Some(&Value::Null));
    assert!(optional.json(br#"{"count":""}"#).is_err());
    assert!(optional.json(br#"{"middle":""}"#).is_err());
    let numeric = Form::new()
        .field(Input::decimal::<4, 2>("amount"))
        .field(Input::date("day"))
        .field(Input::utc_datetime("instant"))
        .field(Input::local_time("local"))
        .field(Input::integer("optional").nullable());
    let ok = numeric.encoded(
        b"amount=9.87&day=2028-02-29&local=00:00&instant=2028-02-29T03:00:00Z&optional=",
    )?;
    assert_eq!(ok.get("optional"), Some(&Value::Null));
    assert!(numeric.json(b"{}")?.get("optional").is_none());
    let Err(Error::Validation(errors)) =
        numeric.encoded(b"amount=1.234&day=2027-02-29&instant=bad&local=24:00")
    else {
        panic!("all malformed fields were accepted")
    };
    assert_eq!(errors.len(), 4);
    for invalid in [
        Form::new().field(Input::text("answer").confirms("absent")),
        Form::new().field(Input::text("token").secret().trim()),
        Form::new().field(Input::text("csrf")),
        Form::new()
            .field(Input::text("x"))
            .field(Input::integer("x")),
        Form::new().field(Input::decimal::<3, 4>("number")),
    ] {
        assert!(matches!(invalid.schema(), Err(Error::Schema(_))));
    }
    Ok(())
}

fn reservation() -> FormView {
    FormView::new(
        "booking.reserve",
        Form::new().field(Input::text("guest").required()),
        || json!({"type":"object"}),
        |ctx, values| async move {
            if values.text("guest")? != "Jo" {
                return Err(Error::field("guest", "invalid_value"));
            }
            if ctx.is_form() {
                Response::redirect("/book/")
            } else {
                ctx.json(json!({}))
            }
        },
    )
}

#[test]
fn duplicate_form_bindings_fail_instead_of_replacing_a_route() -> Result<()> {
    let root = tempfile::tempdir()?;
    for form in [
        reservation().page("/a/", "Book").submit_at("/b/"),
        reservation().submit_at("/a/").page("/b/", "Book"),
        reservation().submit_at("/a/").submit_at("/b/"),
        reservation().api("/a/").api("/b/"),
    ] {
        let app = App::new("Guest list")
            .accounts(Accounts::username())
            .form(form);
        assert!(matches!(
            app.api_only().project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
fn site() -> App {
    let app = App::new("Guest list").accounts(Accounts::username()).form(
        FormView::new(
            "booking.check",
            booking(),
            || json!({"type":"object","properties":{"guest":{"type":"string"}}}),
            |ctx, values| async move {
                if values.text("entry")? != "allow" {
                    return Err(Error::field("entry", "invalid_value"));
                }
                if ctx.is_form() {
                    Response::redirect("/book/")
                } else {
                    ctx.json(json!({"guest":values.text("guest")?}))
                }
            },
        )
        .page("/book/", "Check reservation")
        .api("/api/book/"),
    );
    app.form(reservation().submit_at("/reserve/").api("/api/reserve/"))
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn the_form_post_and_json_endpoint_execute_the_same_checks() -> Result<()> {
    let root = tempfile::tempdir()?;
    let definition = site();
    #[cfg(not(feature = "html"))]
    let definition = definition.api_only();
    let project = definition.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut c = app.client();
    let spec = project.describe();
    let input = &spec["paths"]["/api/book/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"];
    assert_eq!(input, &booking().schema()?);
    assert_eq!(input["properties"]["entry"]["writeOnly"], true);
    for name in ["entry", "verify"] {
        assert!(input["required"].as_array().unwrap().contains(&json!(name)));
    }
    assert_eq!(input["properties"]["verify"]["writeOnly"], true);
    assert_eq!(input["properties"]["count"]["type"], "string");
    assert!(spec["paths"].get("/book/").is_none());
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("staff", &password).await?;
    let payload =
        json!({"guest":" Jo ","count":"1","attending":false,"entry":"allow","verify":"allow"});
    c.post_json("/api/book/", payload.clone())
        .await?
        .expect_status(401);
    c.post_json(
        "/api/auth/login/",
        json!({"username":"staff","password":password}),
    )
    .await?
    .expect_status(200);
    let result = c
        .post_json("/api/book/", payload.clone())
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(result, json!({"guest":"Jo"}));
    let mut bad = payload.clone();
    bad["verify"] = json!("never-replay");
    let response = c.post_json("/api/book/", bad).await?.expect_status(422);
    assert!(!response.text()?.contains("never-replay"));
    assert_eq!(response.json()?["errors"][0]["path"], json!(["verify"]));
    #[cfg(feature = "html")]
    {
        let form = c.get("/book/").await?.expect_status(200);
        let entry = form
            .text()?
            .split("<input ")
            .filter_map(|input| input.split_once('>'))
            .find(|(attrs, _)| attrs.contains("name=\"entry\""))
            .unwrap()
            .0;
        assert!(entry.contains("type=\"password\"") && entry.contains(" required"));
        c.get("/reserve/").await?.expect_status(405);
        let error = c
            .post_form("/reserve/", &[("guest", "do-not-replay")])
            .await?
            .expect_status(422);
        assert!(!error.text()?.contains("do-not-replay"));
        c.post_form("/reserve/", &[("guest", "Jo")])
            .await?
            .expect_status(303);
        for (first, second) in [("secret-mark", "wrong"), ("secret-mark", "secret-mark")] {
            let r = c
                .post_form(
                    "/book/",
                    &[
                        ("guest", "<Jo>"),
                        ("attending", "0"),
                        ("count", "1"),
                        ("entry", first),
                        ("verify", second),
                    ],
                )
                .await?
                .expect_status(422);
            assert!(r.text()?.contains("&lt;Jo&gt;"));
            assert!(!r.text()?.contains(first) && !r.text()?.contains("wrong"));
        }
        c.post_form(
            "/book/",
            &[
                ("guest", "Jo"),
                ("attending", "0"),
                ("count", "1"),
                ("entry", "allow"),
                ("verify", "allow"),
            ],
        )
        .await?
        .expect_status(303);
    }
    app.close().await;
    let app = site().api_only().project(root.path())?.start().await?;
    let mut c = app.client();
    c.get("/book/").await?.expect_status(404);
    c.post_form("/reserve/", &[("guest", "Jo")])
        .await?
        .expect_status(404);
    c.post_json(
        "/api/auth/login/",
        json!({"username":"staff","password":password}),
    )
    .await?
    .expect_status(200);
    let mut incomplete = payload.clone();
    incomplete.as_object_mut().unwrap().remove("entry");
    incomplete["verify"] = json!("untouched-secret");
    let rejected = c
        .post_json("/api/book/", incomplete)
        .await?
        .expect_status(422);
    assert!(!rejected.text()?.contains("untouched-secret"));
    c.post_json("/api/book/", payload).await?.expect_status(200);
    c.post_json("/api/reserve/", json!({"guest":"Jo"}))
        .await?
        .expect_status(200);
    app.close().await;
    Ok(())
}

const TOPICS: &[(&str, &str)] = &[("news", "News & events"), ("books", "Books")];

fn report_form() -> Form {
    Form::new()
        .field(
            Input::text("topic")
                .choices(TOPICS)
                .required()
                .repeated()
                .help("Pick <topics>"),
        )
        .field(
            Input::text("format")
                .choices_for(|actor| {
                    let mut options = vec![("short".into(), "Preview".into())];
                    if actor.is_some_and(Actor::is_staff) {
                        options.push(("full".into(), "Internal export".into()));
                    }
                    options
                })
                .required(),
        )
        .field(Input::text("caption").widget("reports/caption.html").trim())
}

#[test]
fn choice_sets_clean_each_item_without_weakening_scalar_rules() -> Result<()> {
    let form = report_form();
    let fields = form.schema()?["properties"].clone();
    assert_eq!(fields["topic"]["description"], "Pick <topics>");
    assert_eq!(fields["topic"]["minItems"], 1);
    assert_eq!(fields["topic"]["items"]["enum"], json!(["news", "books"]));
    assert_eq!(fields["format"]["x-dynamic-choices"], true);
    assert!(fields["format"].get("enum").is_none());
    for valid in [
        form.json(br#"{"topic":["books","news"],"format":"short"}"#)?,
        form.encoded(b"topic=books&topic=news&format=short")?,
    ] {
        assert_eq!(valid.list("topic")?, &[json!("books"), json!("news")]);
    }
    assert_eq!(
        form.encoded(b"topic=books&format=short")?.list("topic")?,
        &[json!("books")]
    );
    assert!(
        form.encoded(b"topic=news&format=short&format=full")
            .is_err()
    );
    for bad in [
        r#"{"topic":"books","format":"short"}"#,
        r#"{"topic":[],"format":"short"}"#,
        r#"{"topic":["books"],"format":"full"}"#,
        r#"{"topic":["books",null],"format":"short"}"#,
    ] {
        assert!(form.json(bad.as_bytes()).is_err());
    }
    let plain = Form::new().field(Input::integer("ids").min(1).repeated());
    assert_eq!(
        plain.encoded(b"ids=2%0D%0A3")?.get("ids"),
        Some(&json!(["2", "3"]))
    );
    assert_eq!(plain.json(br#"{"ids":[]}"#)?.get("ids"), Some(&json!([])));
    assert!(plain.json(br#"{}"#)?.get("ids").is_none());
    for invalid in [
        Input::text("tag").choices(&[("a", "A"), ("a", "B")]),
        Input::integer("count").min(1).choices(&[("0", "None")]),
        Input::text("agent").secret().widget("reports/caption.html"),
        Input::text("agent").secret().repeated(),
        Input::text("tag").choices(&[]),
    ] {
        assert!(matches!(
            Form::new().field(invalid).schema(),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn report_choices_depend_on_the_current_account_and_widgets_escape_submissions() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let app = || {
        App::new("Reports").accounts(Accounts::username()).form(
            FormView::new(
                "report",
                report_form(),
                || json!({"type":"array"}),
                |ctx, v| async move {
                    if ctx.is_form() {
                        Response::redirect("/report/")
                    } else {
                        ctx.json(v.list("topic")?)
                    }
                },
            )
            .page("/report/", "Report")
            .api("/api/report/"),
        )
    };

    #[cfg(feature = "html")]
    assert!(matches!(app().project(root.path()), Err(Error::Schema(_))));
    let definition=app().template_in("reports","caption.html",r#"<input data-widget="heading" {{ attrs }} value="{{ value if value is not none else '' }}">"#);
    #[cfg(not(feature = "html"))]
    let definition = definition.api_only();
    let project = definition.project(root.path())?;
    assert!(!project.describe().to_string().contains("Internal export"));
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let pw = UuidKey::<()>::new_v4()?.to_string();
    for user in ["viewer", "staff"] {
        let account = app.auth()?.create_user(user, &pw).await?;
        let staff = user == "staff";
        if staff {
            app.auth()?.set_staff(account.id, true).await?;
        }
        let mut c = app.client();
        c.post_json("/api/auth/login/", json!({"username":user,"password":pw}))
            .await?
            .expect_status(200);
        let request = json!({"topic":["books","news"],"format":"full"});
        let response = c.post_json("/api/report/", request).await?;
        if staff {
            assert_eq!(
                response.expect_status(200).json()?,
                json!(["books", "news"])
            );
        } else {
            response.expect_status(422);
        }
        let bad = c
            .post_json(
                "/api/report/",
                json!({"topic":["books","no"],"format":"short"}),
            )
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(bad["errors"][0]["path"], json!(["topic", "1"]));

        #[cfg(feature = "html")]
        {
            let view = c.get("/report/").await?.expect_status(200);
            let page = view.text()?;
            assert!(page.contains(" multiple") && page.contains("News &amp; events"));
            assert!(
                page.contains("Pick &lt;topics&gt;") && page.contains("data-widget=\"heading\"")
            );
            assert_eq!(page.contains("Internal export"), staff);
            let bad = c
                .post_form(
                    "/report/",
                    &[
                        ("topic", "news"),
                        ("topic", "books"),
                        ("format", "missing"),
                        ("caption", "<bad>"),
                    ],
                )
                .await?
                .expect_status(422);
            let rendered = bad.text()?;
            assert!(rendered.contains("&lt;bad&gt;") && !rendered.contains("<bad>"));
            assert!(
                rendered.contains("value=\"news\" selected")
                    && rendered.contains("value=\"books\" selected")
            );
            c.post_form(
                "/report/",
                &[("topic", "news"), ("topic", "books"), ("format", "full")],
            )
            .await?
            .expect_status(if staff { 303 } else { 422 });
            c.post_form(
                "/report/",
                &[("topic", "news"), ("format", "short"), ("format", "short")],
            )
            .await?
            .expect_status(400);
        }
    }
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn a_model_form_reuses_choice_rules_and_preserves_nullable_selection() -> Result<()> {
    #[derive(Model)]
    #[model(name = "catalog.Story", table = "catalog_story")]
    #[schema(fields(id, topic, version))]
    struct Story {
        id: Key<Self>,
        topic: Option<String>,
        version: Revision,
    }
    impl Policy for Story {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
        fn can_create(_: &Actor) -> bool {
            true
        }
        fn allows(&self, _: &Actor, action: Action) -> bool {
            action == Action::Edit
        }
    }

    let root = tempfile::tempdir()?;
    let schema = Schema::new()
        .field(
            Story::TOPIC,
            FieldOptions::new().help("Story type").choices(TOPICS),
        )
        .create_inputs(
            Form::new().field(Input::text("tags").choices(TOPICS).repeated().required()),
        );
    let site = App::new("Stories").accounts(Accounts::username()).mount(
        Resource::<Story>::new()
            .api("/api/stories/")
            .pages("/stories/")
            .with_schema(schema),
    );
    #[cfg(not(feature = "html"))]
    let site = site.api_only();
    let project = site.project(root.path())?;
    let schema = project.describe();
    let fields = &schema["paths"]["/api/stories/"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"]["properties"];
    assert_eq!(fields["topic"]["description"], "Story type");
    assert_eq!(fields["topic"]["enum"], json!(["news", "books", null]));
    assert_eq!(fields["tags"]["items"]["enum"], json!(["news", "books"]));
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let pw = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("author", &pw).await?;
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":"author","password":pw}),
    )
    .await?
    .expect_status(200);
    c.post_json("/api/stories/", json!({"topic":"unlisted","tags":["news"]}))
        .await?
        .expect_status(422);
    c.post_json("/api/stories/", json!({"topic":"news","tags":["books"]}))
        .await?
        .expect_status(201);
    c.patch_json("/api/stories/1/", json!({"topic":"inactive","version":1}))
        .await?
        .expect_status(422);
    #[cfg(feature = "html")]
    {
        let response = c.get("/stories/1/edit/").await?.expect_status(200);
        assert!(response.text()?.contains("value=\"news\" selected"));
        assert!(!response.text()?.contains("topic:blank"));
        c.post_form(
            "/stories/new/",
            &[("topic", "books"), ("tags", "books"), ("tags", "news")],
        )
        .await?
        .expect_status(303);
        c.post_form("/stories/1/edit/", &[("topic", ""), ("version", "1")])
            .await?
            .expect_status(303);
        assert_eq!(
            c.get("/api/stories/1/").await?.json()?.get("topic"),
            Some(&Value::Null)
        );
    }
    app.close().await;
    Ok(())
}
