use nuages::prelude::*;
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "schedule.Talk", table = "schedule_talk")]
#[schema(fields(id, title, track, price, capacity))]
struct Talk {
    id: Key<Self>,
    #[column(max_len = 12)]
    title: String,
    #[column(max_len = 4)]
    track: String,
    price: Decimal<4, 2>,
    #[column(min = 1)]
    capacity: i64,
    #[column(private)]
    note: String,
}

fn talk() -> Form {
    Form::new()
        .field(Input::for_create(Talk::TITLE).non_blank())
        .field(Input::for_create(Talk::TRACK).pattern("^[A-Z]+$"))
        .field(Input::for_create(Talk::PRICE).non_negative())
        .field(Input::for_create(Talk::CAPACITY).json_u32())
}

#[test]
fn model_assignments_follow_the_selected_source_and_operation() -> Result<()> {
    #[derive(Model)]
    #[model(name = "schedule.Part", table = "schedule_part")]
    #[schema(fields(id, title))]
    struct Part {
        id: Key<Self>,
        title: Option<String>,
    }

    let form = Form::new()
        .field(Input::for_create(Talk::TITLE).alias("caption").trim())
        .field(
            Input::for_update(Part::TITLE)
                .alias("part")
                .trim()
                .empty_as_null(),
        )
        .field(Input::for_value(Talk::CAPACITY))
        .field(Input::text("track"))
        .field(Input::text("note").secret());
    let json = br#"{"caption":"  Music ","part":"  ","capacity":"5","track":"x","note":"x"}"#;
    let html = b"caption=++Music+&part=++&capacity=5&track=x&note=x";
    for values in [form.json(json)?, form.encoded(html)?] {
        assert_eq!(values.text("caption")?, "Music");
        assert_eq!(values.get("part"), Some(&Value::Null));
        let fields = values.create_assignments::<Talk>()?;
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].field().name, "title");
    }
    assert!(form.json(json)?.create_assignments::<Part>().is_err());
    assert!(form.json(json)?.update_assignments::<Talk>().is_err());
    assert_eq!(form.json(json)?.update_assignments::<Part>()?.len(), 1);
    assert!(
        form.encoded(b"caption=Hi")?
            .update_assignments::<Part>()?
            .is_empty()
    );
    assert_eq!(
        form.schema()?["properties"]["part"]["x-empty-as-null"],
        true
    );
    assert!(
        Form::new()
            .field(Input::text("name").empty_as_null())
            .schema()
            .is_err()
    );
    let duplicate = form.field(Input::for_create(Talk::TITLE).alias("duplicate"));
    assert!(
        duplicate
            .encoded(b"caption=first&duplicate=second")?
            .create_assignments::<Talk>()
            .is_err()
    );
    let dto = talk().json(br#"{"title":"Solo","track":"B","price":"3.50","capacity":21}"#)?;
    assert_eq!(dto.create_assignments::<Talk>()?.len(), 4);
    Ok(())
}

#[test]
fn model_quantity_and_wire_schema_share_the_positive_integer_range() -> Result<()> {
    #[derive(Model)]
    #[model(name = "test.Stock", table = "stock")]
    struct Stock {
        id: Key<Self>,
        #[column(min = 1)]
        seats: i64,
        #[column(private)]
        cost: i64,
    }
    let arg = Form::new().field(Input::for_value(Stock::SEATS).required());
    assert!(arg.json(br#"{"seats":"2"}"#).is_ok());
    assert!(arg.encoded(b"seats=0").is_err());
    assert!(
        Form::new()
            .field(Input::for_create(Stock::SEATS))
            .schema()
            .is_err()
    );
    for denied in [
        Input::for_value(Stock::COST),
        Input::for_value(Stock::ID),
        Input::for_value(Stock::SEATS).min(0),
    ] {
        assert!(Form::new().field(denied).schema().is_err());
    }
    let form = Form::new().field(Input::for_create(Talk::CAPACITY).alias("seats"));
    let spec = form.schema()?;
    let standard = jsonschema::draft202012::new(&spec).unwrap();
    assert_eq!(spec["required"], json!(["seats"]));
    for (raw, valid) in [
        ("1", true),
        ("9223372036854775807", true),
        ("0", false),
        ("-1", false),
        ("+1", false),
        ("01", false),
        ("9223372036854775808", false),
    ] {
        let request = json!({"seats":raw});
        assert_eq!(standard.is_valid(&request), valid, "{raw}");
        assert_eq!(form.json(&serde_json::to_vec(&request)?).is_ok(), valid);
        assert_eq!(
            form.encoded(format!("seats={raw}").as_bytes()).is_ok(),
            valid
        );
    }
    Ok(())
}

#[test]
fn a_standard_validator_accepts_every_valid_spelling_of_trimmed_text() -> Result<()> {
    let form = Form::new().field(Input::text("title").trim().max_len(32).required());
    let spec = form.schema()?;
    let standard = jsonschema::draft202012::new(&spec).unwrap();
    let limit = "가".repeat(32);
    for (body, accepted) in [
        (json!({"title":"Hello"}), true),
        (json!({"title":"  Hello  "}), true),
        (json!({"title":"   "}), false),
        (json!({"title":"\u{3000}"}), false),
        (json!({"title":""}), false),
        (json!({"title":limit}), true),
        (json!({"title":"가".repeat(33)}), false),
        (json!({"title":format!(" {limit} ")}), true),
        (json!({"title":123}), false),
        (json!({"title":"Hello", "extra":false}), false),
        (json!({"title":"Hello", "id":"1"}), false),
        (json!({"title":"\u{0085}\t"}), false),
        (json!({"title":"\u{feff}"}), true),
        (json!({"title":" \x00 "}), false),
        (
            json!({"title":format!(" \u{0085}{}\u{3000}", "🌻".repeat(32))}),
            true,
        ),
    ] {
        assert_eq!(standard.is_valid(&body), accepted, "{body}");
        assert_eq!(
            form.json(&serde_json::to_vec(&body)?).is_ok(),
            accepted,
            "{body}"
        );
    }
    // Only a consumer that applies x-trim can check the exact length of a
    // padded value. Validate the same schema again on the canonical spelling.
    let too_long = json!({"title":format!(" {} ", "🌻".repeat(33))});
    assert!(standard.is_valid(&too_long));
    assert!(!standard.is_valid(&json!({"title":"🌻".repeat(33)})));
    assert!(matches!(
        form.json(&serde_json::to_vec(&too_long)?),
        Err(Error::Validation(_))
    ));
    Ok(())
}

#[test]
fn nullable_choice_schema_accepts_the_same_empty_spelling_as_the_binder() -> Result<()> {
    let choice = || Input::text("tier").nullable().choices(&[("pro", "Pro")]);
    for input in [choice(), choice().trim()] {
        let form = Form::new().field(input.empty_as_null());
        let spec = form.schema()?;
        let standard = jsonschema::draft202012::new(&spec).unwrap();
        for (value, accepted) in [
            (json!(null), true),
            (json!(""), true),
            (json!("pro"), true),
            (json!("other"), false),
        ] {
            let body = json!({"tier":value});
            assert_eq!(standard.is_valid(&body), accepted, "{body}");
            let bound = form.json(&serde_json::to_vec(&body)?);
            assert_eq!(bound.is_ok(), accepted, "{body}");
            if value == "" || value.is_null() {
                assert_eq!(bound?.get("tier"), Some(&Value::Null));
            }
        }
        assert_eq!(form.encoded(b"tier=")?.get("tier"), Some(&Value::Null));
        assert!(form.json(b"{}")?.get("tier").is_none());
    }
    let strict = Form::new().field(choice());
    let spec = strict.schema()?;
    let standard = jsonschema::draft202012::new(&spec).unwrap();
    assert!(!standard.is_valid(&json!({"tier":""})));
    assert!(strict.json(br#"{"tier":""}"#).is_err());
    Ok(())
}

#[test]
fn trimmed_patterns_choices_and_items_apply_to_the_canonical_value() -> Result<()> {
    let form = Form::new()
        .field(
            Input::text("area")
                .nullable()
                .trim()
                .choices(&[("EU", "Europe")]),
        )
        .field(
            Input::text("codes")
                .repeated()
                .trim()
                .pattern("^[A-Z]+$")
                .non_blank()
                .max_len(2),
        );
    let spec = form.schema()?;
    let standard = jsonschema::draft202012::new(&spec).unwrap();
    for (body, accepted) in [
        (json!({"area":" EU ", "codes":["A ","\u{3000}BC "]}), true),
        (json!({"area":null,"codes":["AB"]}), true),
        (json!({"area":"US"}), false),
        (json!({"codes":["a"]}), false),
        (json!({"codes":["\u{3000}"]}), false),
    ] {
        assert_eq!(standard.is_valid(&body), accepted, "{body}");
        assert_eq!(
            form.json(&serde_json::to_vec(&body)?).is_ok(),
            accepted,
            "{body}"
        );
    }
    let invalid = json!({"area":" US ", "codes":[" X9 "]});
    assert!(standard.is_valid(&invalid));
    let Err(Error::Validation(errors)) = form.json(&serde_json::to_vec(&invalid)?) else {
        panic!("invalid normalized values must still fail binding");
    };
    assert_eq!(errors[0].path, ["area"]);
    assert_eq!(errors[1].path, ["codes", "0"]);
    Ok(())
}

#[test]
fn form_and_schema_agree_on_narrowed_columns() -> Result<()> {
    let form = talk();
    let schema = form.schema()?;
    let validate = jsonschema::draft202012::new(&schema).unwrap();
    let fields = &schema["properties"];
    assert_eq!(fields["title"]["maxLength"], 12);
    assert_eq!(fields["price"]["x-precision"], 4);
    assert_eq!(fields["price"]["x-scale"], 2);
    assert_eq!(fields["capacity"]["type"], "integer");
    assert_eq!(fields["capacity"]["x-integer-token"], true);
    assert_eq!(fields["capacity"]["minimum"], 1);
    assert_eq!(fields["capacity"]["maximum"], u32::MAX);
    let input = json!({"title":"  제목  ", "track":"AB", "price":"99.99", "capacity":u32::MAX});
    assert!(validate.is_valid(&input));
    let bound = form.json(&serde_json::to_vec(&input)?)?;
    assert_eq!(bound.integer("capacity")?, i64::from(u32::MAX));
    assert_eq!(bound.text("title")?, "  제목  ");
    let html = form.encoded(b"title=+T+&track=AB&price=0&capacity=4294967295")?;
    assert_eq!(html.get("capacity"), bound.get("capacity"));
    assert_eq!(html.text("title")?, " T ");
    for (name, value) in [
        ("title", json!("\u{0085}\t ")),
        ("title", json!("\u{feff}")),
        ("title", json!("A".repeat(13))),
        ("title", json!("a\0b")),
        ("track", json!("ABCDE")),
        ("track", json!("A4")),
        ("price", json!("-0.01")),
        ("price", json!("-0.0")),
        ("price", json!("0.001")),
        ("price", json!("100")),
        ("price", json!(1.5)),
        ("capacity", json!("1")),
        ("capacity", json!(0)),
        ("capacity", json!(4294967296_u64)),
        ("capacity", Value::Null),
    ] {
        let mut attempt = input.clone();
        attempt[name] = value;
        let expected = attempt["title"] == "\u{feff}";
        assert_eq!(validate.is_valid(&attempt), expected, "{attempt}");
        assert_eq!(
            form.json(&serde_json::to_vec(&attempt)?).is_ok(),
            expected,
            "{attempt}"
        );
    }
    // JSON Schema treats 1.0 as mathematically integral. Serde u32 and
    // the checked form require an actual JSON integer token.
    for token in ["1.0", "1e0"] {
        let body = format!(r#"{{"title":"T","track":"AB","price":"0","capacity":{token}}}"#);
        assert!(form.json(body.as_bytes()).is_err());
    }
    for capacity in ["0", "01", "-1", "4294967296", "1.5"] {
        assert!(
            form.encoded(format!("title=T&track=AB&price=0&capacity={capacity}").as_bytes())
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn optional_and_repeated_numbers_keep_their_shape() -> Result<()> {
    let form = Form::new()
        .field(
            Input::integer("count")
                .json_u32()
                .nullable()
                .choices(&[("0", "none"), ("7", "seven")]),
        )
        .field(Input::integer("levels").json_u32().repeated())
        .field(Input::integer("balance"));
    let schema = form.schema()?;
    let validate = jsonschema::draft202012::new(&schema).unwrap();
    let payload = json!({"count":7,"levels":[0,1],"balance":"-2"});
    assert!(validate.is_valid(&payload));
    assert!(validate.is_valid(&json!({"count":null})));
    assert!(!validate.is_valid(&json!({"count":"7"})));
    assert!(form.json(b"{}")?.get("count").is_none());
    assert_eq!(
        form.json(br#"{"count":null}"#)?.get("count"),
        Some(&Value::Null)
    );
    assert!(form.json(br#"{"count":3}"#).is_err());
    assert!(form.json(br#"{"balance":7}"#).is_err());
    for v in [
        form.json(&serde_json::to_vec(&payload)?)?,
        form.encoded(b"count=7&levels=0&levels=1&balance=-2")?,
    ] {
        assert_eq!(v.integer("count")?, 7);
        assert_eq!(v.list("levels")?, [json!(0), json!(1)]);
        assert_eq!(v.text("balance")?, "-2");
    }
    let Err(Error::Validation(errors)) = form.json(br#"{"levels":[0,"1"]}"#) else {
        panic!("wrong element type accepted")
    };
    assert_eq!(errors[0].path, ["levels", "1"]);
    Ok(())
}

#[test]
fn invalid_rules_fail_at_declaration() {
    for field in [
        Input::text("x").pattern("("),
        Input::integer("x").pattern("[a-z]"),
        Input::text("x").json_u32(),
        Input::integer("x").json_u32().min(4294967296),
        Input::integer("x")
            .json_u32()
            .choices(&[("-1", "negative")]),
        Input::for_create(Talk::NOTE).non_blank(),
        Input::for_create(Talk::TITLE).max_len(60).non_blank(),
        Input::for_create(Talk::CAPACITY).min(0).json_u32(),
        Input::for_create(Talk::CAPACITY).non_negative(),
        Input::for_create(Talk::PRICE).non_blank(),
        Input::text("x")
            .pattern("^[a-z]+$")
            .choices(&[("A", "first")]),
    ] {
        assert!(matches!(
            Form::new().field(field).schema(),
            Err(Error::Schema(_))
        ));
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn actual_routes_use_one_form_pass_and_do_not_echo_unknown_values() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static CHECKS: AtomicUsize = AtomicUsize::new(0);
    #[derive(serde::Deserialize)]
    struct Request {
        capacity: u32,
        price: Decimal<4, 2>,
    }
    let form = talk().validate_with(|_| {
        CHECKS.fetch_add(1, Relaxed);
        Ok(())
    });
    let output = || json!({"type":"object"});
    let action = FormView::new("tickets", form.clone(), output, |ctx, v| async move {
        assert_eq!(v.integer("capacity")?, 3);
        if ctx.is_form() {
            Response::redirect("/tickets/")
        } else {
            ctx.json(json!({}))
        }
    })
    .page("/tickets/", "Talk")
    .api("/api/tickets/");
    let definition = App::new("Tickets")
        .accounts(Accounts::username())
        .form(action)
        .route(Route::post(
            "custom",
            "/api/custom/",
            form,
            output,
            |mut ctx| async move {
                let input: Request = ctx.input()?;
                ctx.json(json!({"capacity":input.capacity,"price":input.price}))
            },
        ));
    #[cfg(not(feature = "html"))]
    let definition = definition.api_only();
    let root = tempfile::tempdir()?;
    let project = definition.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.test_user("editor").await?.login().await?;
    let spec = client
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let mut good = json!({"title":"한글","track":"A","capacity":3,"price":"0.5"});
    for path in ["/api/tickets/", "/api/custom/"] {
        let declared =
            &spec["paths"][path]["post"]["requestBody"]["content"]["application/json"]["schema"];
        assert_eq!(declared, &talk().schema()?);
        let response = client
            .post_json(path, good.clone())
            .await?
            .expect_status(200);
        if path == "/api/custom/" {
            assert_eq!(response.json()?, json!({"capacity":3,"price":"0.50"}));
        }
    }
    assert_eq!(CHECKS.load(Relaxed), 2);
    good["extra"] = json!("not-a-public-value");
    let rejected = client
        .post_json("/api/custom/", good)
        .await?
        .expect_status(422);
    assert!(!rejected.text()?.contains("not-a-public-value"));
    assert_eq!(rejected.json()?["errors"][0]["path"], json!(["extra"]));
    assert_eq!(rejected.json()?["errors"][0]["code"], "unknown_field");
    assert_eq!(CHECKS.load(Relaxed), 2);
    #[cfg(feature = "html")]
    {
        client
            .post_form(
                "/tickets/",
                &[
                    ("title", " "),
                    ("track", "A"),
                    ("capacity", "3"),
                    ("price", "1.20"),
                ],
            )
            .await?
            .expect_status(422);
        client
            .post_form(
                "/tickets/",
                &[
                    ("title", "T"),
                    ("track", "A"),
                    ("capacity", "3"),
                    ("price", "1.20"),
                ],
            )
            .await?
            .expect_status(303);
        assert_eq!(CHECKS.load(Relaxed), 3);
    }
    app.close().await;
    Ok(())
}
