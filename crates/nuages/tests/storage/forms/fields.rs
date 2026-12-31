use nuages::prelude::*;
use serde_json::{Value, json};

fn need_value(value: &Option<i64>) -> std::result::Result<(), &'static str> {
    value.map(|_| ()).ok_or("missing_score")
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn omitted_nulls_use_the_create_validator_and_conversion_preserves_messages() -> Result<()> {
    #[derive(Model)]
    #[model(name = "desk.Score", table = "form_score")]
    #[schema(fields(id, score, scored))]
    struct Score {
        id: Key<Self>,
        #[column(validate=need_value)]
        score: Option<i64>,
        #[column(error_messages(invalid_value = "Use YYYY-MM-DD"))]
        scored: Option<Date>,
    }
    impl Policy for Score {
        const STAFF_PERMISSIONS: bool = true;
    }
    let f = Form::for_model::<Score>().fields(|s| s.score);
    assert!(f.json(b"{}").is_err());
    assert!(f.json(br#"{"score":null}"#).is_err());
    let patch = Form::for_model::<Score>().update().fields(|s| s.score);
    assert!(patch.json(b"{}")?.get("score").is_none());
    let app = App::new("Desk")
        .accounts(Accounts::username())
        .model::<Score>()
        .resource(Resource::<Score>::new().name("desk.scores").api("/scores/"))
        .test()
        .await?;
    assert!(matches!(
        app.scope(Score::create([])).await,
        Err(Error::Validation(_))
    ));
    let mut client = app.staff::<Score>("scorekeeper", &Permission::ALL).await?;
    client
        .post_json("/scores/", json!({}))
        .await?
        .expect_status(422);
    let bad = client
        .post_json("/scores/", json!({"score":"5","scored":"no date"}))
        .await?
        .expect_status(422);
    assert!(bad.text()?.contains("Use YYYY-MM-DD"));
    let saved = app
        .scope(Score::create([Score::SCORE.set(Some(9))]))
        .await?;
    let updated = app
        .scope(Score::update(
            saved.id,
            None,
            [Score::SCORED.set(Some("2027-01-01".parse()?))],
        ))
        .await?;
    assert_eq!(updated.score, Some(9));
    app.close().await?;
    Ok(())
}

fn consent(value: &bool) -> std::result::Result<(), &'static str> {
    if *value { Ok(()) } else { Err("must_agree") }
}

#[derive(Model)]
#[model(name = "desk.Consent", table = "form_consent")]
#[schema(fields(id, agreed, phrase(write_only)))]
struct Consent {
    id: Key<Self>,
    #[column(validate=consent)]
    agreed: bool,
    #[column(help = "At least two words")]
    phrase: String,
}
impl Policy for Consent {
    const STAFF_PERMISSIONS: bool = true;
}

#[test]
fn synthetic_controls_and_transport_overrides_keep_the_field_contract() -> Result<()> {
    let check = Form::new().field(Input::for_value(Consent::AGREED));
    for result in [
        check.encoded(b""),
        check.encoded(b"agreed=0"),
        check.json(br#"{"agreed":false}"#),
    ] {
        let Err(Error::Validation(errors)) = result else {
            panic!("unchecked consent accepted");
        };
        assert_eq!(errors[0].code, "must_agree");
    }
    assert!(check.encoded(b"agreed=on")?.boolean("agreed")?);
    for input in [
        Input::for_create(Settings::NOTE).empty_as_null(),
        Input::for_create(Settings::NOTE).trim().empty_as_null(),
    ] {
        let f = Form::new().field(input);
        assert_eq!(f.json(br#"{"note":""}"#)?.get("note"), Some(&Value::Null));
        let shape = f.schema()?;
        let note = &shape["properties"]["note"];
        assert!(note.get("minLength").is_none() && note.pointer("/else/minLength").is_none());
    }
    let root = tempfile::tempdir()?;
    let project = App::new("Desk")
        .accounts(Accounts::username())
        .mount(Resource::<Consent>::new().api("/consent/"))
        .project(root.path())?;
    let api = project.describe();
    let field = &api["paths"]["/consent/"]["post"]["requestBody"]["content"]["application/json"]["schema"]
        ["properties"]["phrase"];
    assert_eq!(field["description"], "At least two words");
    assert_eq!(field["writeOnly"], true);
    Ok(())
}

fn pairs(value: &u16) -> std::result::Result<(), &'static str> {
    if value % 2 == 0 { Ok(()) } else { Err("pairs") }
}

#[derive(Model)]
#[model(name = "desk.Settings", table = "form_settings")]
#[schema(fields(id, caption, note, seats, internal))]
struct Settings {
    id: Key<Self>,
    #[column(blank, help = "Optional short label")]
    caption: String,
    #[column(blank = false)]
    note: Option<String>,
    #[column(validate=pairs, error_messages(pairs="Choose an even number"))]
    seats: u16,
    #[column(editable = false, default = "system")]
    internal: String,
}
impl Policy for Settings {
    const STAFF_PERMISSIONS: bool = true;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn field_rules_follow_form_resource_and_direct_writes() -> Result<()> {
    let form = Form::for_model::<Settings>().fields(|s| (s.caption, s.note, s.seats));
    let spec = form.schema()?;
    let fields = &spec["properties"];
    assert_eq!(fields["caption"]["description"], "Optional short label");
    assert!(fields["caption"].get("minLength").is_none());
    assert_eq!(fields["note"]["minLength"], 1);
    let body = json!({"caption":"","note":null,"seats":4});
    assert!(form.json(br#"{"caption":"","note":"","seats":4}"#).is_err());
    for bad in [
        form.encoded(b"caption=&seats=3"),
        form.json(br#"{"caption":"","seats":3}"#),
    ] {
        let Err(Error::Validation(errors)) = bad else {
            panic!("expected pairs")
        };
        assert_eq!(errors[0].code, "pairs");
        assert_eq!(errors[0].params["message"], "Choose an even number");
    }
    let data = form.json(&serde_json::to_vec(&body)?)?;
    let app = App::new("Desk")
        .accounts(Accounts::username())
        .model::<Settings>()
        .resource(
            Resource::<Settings>::new()
                .name("desk.settings")
                .api("/settings/"),
        )
        .test()
        .await?;
    let row = app
        .scope(Settings::create(data.create_assignments::<Settings>()?))
        .await?;
    assert_eq!(row.internal, "system");
    assert!(
        app.scope(Settings::update(row.id, None, [Settings::SEATS.set(1)]))
            .await
            .is_err()
    );
    let mut client = app.staff::<Settings>("editor", &Permission::ALL).await?;
    client
        .post_json("/settings/", body)
        .await?
        .expect_status(201);
    client
        .post_json("/settings/", json!({"caption":"","seats":1}))
        .await?
        .expect_status(422);
    client
        .post_json(
            "/settings/",
            json!({"caption":"","seats":4,"internal":"forged"}),
        )
        .await?
        .expect_status(403);
    app.close().await?;
    Ok(())
}

#[derive(Model)]
#[model(name = "desk.Profile", table = "form_profile")]
#[schema(fields(
    id,
    code(create_only),
    display,
    tagline,
    subscribed,
    level,
    reason(update_only),
    approved(read_only),
    modified
))]
struct Profile {
    id: Key<Self>,
    #[column(max_len = 12)]
    code: String,
    #[column(max_len = 16)]
    display: String,
    tagline: Option<String>,
    #[column(default = true)]
    subscribed: bool,
    #[column(min = 0, default = 0)]
    level: i64,
    reason: Option<String>,
    #[column(default = false)]
    approved: bool,
    #[column(private)]
    internal: Option<String>,
    #[column(auto_now)]
    modified: UtcDateTime,
}

fn signup() -> Form {
    Form::for_model::<Profile>()
        .fields(|p| {
            (
                p.code,
                p.display.input(|i| i.alias("nickname").trim().non_blank()),
                p.tagline,
                p.subscribed,
            )
        })
        .field(Input::text("password").secret().required())
        .field(Input::text("password_confirm").confirms("password"))
        .field(Input::boolean("terms").required())
        .validate_with(|values| {
            if !values.boolean("terms")? {
                return Err(Error::field("terms", "required"));
            }
            Ok(())
        })
}

#[test]
fn create_and_patch_keep_the_selected_direction_and_omit_extra_inputs() -> Result<()> {
    let form = signup();
    let body = json!({"code":"ABC","nickname":"  Kim  ","password":"secret","password_confirm":"secret","terms":true});
    let fields = &form.schema()?["properties"];
    assert_eq!(fields["nickname"]["else"]["maxLength"], 16);
    assert_eq!(fields["password_confirm"]["x-confirms"], "password");
    assert!(fields.get("internal").is_none() && fields.get("modified").is_none());
    for values in [
        form.json(&serde_json::to_vec(&body)?)?,
        form.encoded(b"code=ABC&nickname=++Kim++&password=secret&password_confirm=secret&terms=1")?,
    ] {
        assert_eq!(values.text("nickname")?, "Kim");
        assert!(values.get("password_confirm").is_none());
        assert!(values.get("subscribed").is_none());
        let fields = values.create_assignments::<Profile>()?;
        assert_eq!(
            fields.iter().map(|a| a.field().name).collect::<Vec<_>>(),
            ["code", "display"]
        );
    }
    for (name, value) in [
        ("internal", json!("hidden")),
        ("approved", json!(true)),
        ("modified", json!("2000-01-01T00:00:00Z")),
        ("display", json!("wrong alias")),
        ("terms", json!(false)),
        ("password_confirm", json!("mismatch")),
    ] {
        let mut invalid = body.clone();
        invalid[name] = value;
        assert!(
            matches!(
                form.json(&serde_json::to_vec(&invalid)?),
                Err(Error::Validation(_))
            ),
            "{name}"
        );
    }

    let edit = Form::for_model::<Profile>().update().fields(|p| {
        (
            p.display.input(Input::trim),
            p.tagline,
            p.subscribed,
            p.level,
            p.reason,
        )
    });
    assert!(edit.schema()?.get("required").is_none());
    for empty in [
        edit.encoded(b"")?,
        edit.json(b"{}")?,
        edit.encoded(b"subscribed=")?,
    ] {
        assert!(empty.update_assignments::<Profile>()?.is_empty());
    }
    for values in [
        edit.encoded(b"tagline=&subscribed=0&level=0")?,
        edit.json(br#"{"tagline":null,"subscribed":false,"level":"0"}"#)?,
    ] {
        assert_eq!(values.get("tagline"), Some(&Value::Null));
        assert!(!values.boolean("subscribed")?);
        assert_eq!(values.integer("level")?, 0);
        assert_eq!(values.update_assignments::<Profile>()?.len(), 3);
    }
    assert!(edit.encoded(b"code=replaced").is_err());
    assert!(edit.json(br#"{"level":"-1"}"#).is_err());
    assert!(
        edit.json(br#"{"reason":"repair"}"#)?
            .create_assignments::<Profile>()
            .is_err()
    );
    Ok(())
}

#[test]
fn refinement_never_grants_a_different_column_or_operation() {
    for form in [
        Form::for_model::<Profile>().fields(|p| p.approved),
        Form::for_model::<Profile>().fields(|p| p.internal),
        Form::for_model::<Profile>().fields(|p| p.modified),
        Form::for_model::<Profile>().fields(|p| p.reason),
        Form::for_model::<Profile>().update().fields(|p| p.code),
        Form::for_model::<Profile>().fields(|p| p.code.input(|_| Input::text("code"))),
        Form::for_model::<Profile>()
            .fields(|p| p.display.input(|_| Input::for_update(Profile::DISPLAY))),
        Form::for_model::<Profile>()
            .fields(|p| p.display.input(|_| Input::for_create(Profile::CODE))),
        Form::for_model::<Profile>()
            .fields(|p| (p.display, p.display.input(|i| i.alias("duplicate")))),
        Form::for_model::<Profile>().fields(|p| p.display.input(|i| i.max_len(17))),
    ] {
        assert!(matches!(form.schema(), Err(Error::Schema(_))));
    }
}
