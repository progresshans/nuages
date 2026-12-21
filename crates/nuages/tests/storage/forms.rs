//! An independent confirmation form with one set of fields for both transports.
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
