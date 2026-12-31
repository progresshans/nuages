use nuages::prelude::*;
use serde_json::{Value, json};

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
