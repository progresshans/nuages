//! A single set of inputs crosses a generated resource, FormView and
//! manually written POST/PATCH handlers. None relies on Serde length checks.
use nuages::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "catalog.Entry", table = "catalog_entry")]
#[schema(fields(id, title, amount, note, version))]
struct Entry {
    id: Key<Self>,
    #[column(max_len = 5)]
    title: String,
    #[column(min = 0)]
    amount: i64,
    note: Option<String>,
    version: Revision,
}

impl Policy for Entry {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(_: &Actor) -> bool {
        true
    }
}

schema!(Title for Entry, fields(id, title), read_only);

#[test]
fn direct_integer_inputs_use_the_same_rules_as_model_forms() -> Result<()> {
    let form = Form::new().field(Input::for_create(Entry::AMOUNT));
    for raw in ["0", "1", "9007199254740993", "9223372036854775807"] {
        let json = serde_json::to_vec(&json!({"amount":raw}))?;
        let parsed = Entry::AMOUNT.parse_integer(raw).unwrap();
        assert_eq!(parsed, form.json(&json)?.integer("amount")?);
        assert_eq!(parsed.to_string(), raw);
    }
    for raw in [
        "",
        "-0",
        "+1",
        "01",
        "-01",
        "1.0",
        "1e3",
        " 1",
        "1 ",
        "1é",
        "9223372036854775808",
        "-9223372036854775809",
        "-9223372036854775808",
        "-1",
    ] {
        let direct = Entry::cols().amount.parse_integer(raw).unwrap_err();
        let json = serde_json::to_vec(&json!({"amount":raw}))?;
        let Err(Error::Validation(errors)) = form.json(&json) else {
            panic!("model form accepted a noncanonical or out-of-range value")
        };
        assert_eq!(errors.len(), 1);
        assert_eq!(
            serde_json::to_value(&direct)?,
            serde_json::to_value(&errors[0])?
        );
        assert_eq!(direct.path, ["amount"]);
        let below_min = matches!(raw, "-9223372036854775808" | "-1");
        assert_eq!(
            direct.code,
            if below_min {
                "too_small"
            } else {
                "invalid_value"
            }
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct Message {
    title: String,
}

fn title() -> Value {
    json!({"type":"object","properties":{"title":{"type":"string","minLength":1,"maxLength":5}},
        "additionalProperties":false,"required":["title"]})
}

#[tokio::test]
async fn typed_input_paths_stop_at_declared_names_and_never_echo_custom_errors() -> Result<()> {
    #[derive(Deserialize)]
    struct Day {
        #[serde(rename = "startsOn")]
        starts_on: Date,
    }
    #[derive(Deserialize)]
    struct Schedule {
        days: Vec<Day>,
        notes: std::collections::BTreeMap<String, Date>,
    }
    let route = Route::post(
        "dates",
        "/dates/",
        || {
            json!({"type":"object","required":["days","notes"],"additionalProperties":false,"properties":{
                "days":{"type":"array","items":{"type":"object","required":["startsOn"],
                    "properties":{"startsOn":{"type":"string","format":"date"}}}},
                "notes":{"type":"object","additionalProperties":{"type":"string"}}
            }})
        },
        || json!({"type":"integer"}),
        |mut ctx| async move {
            let value: Schedule = ctx.input()?;
            let valid = value
                .days
                .iter()
                .filter(|day| day.starts_on.to_string() == "2028-02-29")
                .count();
            ctx.json(valid + value.notes.len())
        },
    );
    let root = tempfile::tempdir()?;
    let project = App::new("Dates")
        .accounts(Accounts::username())
        .route(route)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.test_user("planner").await?.login().await?;
    let valid = json!({"startsOn":"2028-02-29"});
    let input = json!({"days":[valid,valid],"notes":{}});
    assert_eq!(
        client
            .post_json("/dates/", input.clone())
            .await?
            .expect_status(200)
            .json()?,
        json!(2)
    );
    let mut invalid = input.clone();
    invalid["days"][1]["startsOn"] = json!("2027-02-29");
    let mut dynamic = input;
    dynamic["notes"]["name-must-not-leak"] = json!("not-a-date");
    for (body, path) in [
        (invalid, json!(["days", "1", "startsOn"])),
        (dynamic, json!(["notes"])),
    ] {
        let response = client.post_json("/dates/", body).await?.expect_status(422);
        let problem = response.json()?;
        assert_eq!(problem["errors"][0]["path"], path);
        assert_eq!(problem["errors"][0]["code"], "invalid_input");
        for private in ["2027-02-29", "name-must-not-leak", "not-a-date"] {
            assert!(!response.text()?.contains(private));
        }
    }
    app.close().await;
    Ok(())
}

async fn echo(mut ctx: Context) -> Result<Response> {
    let msg: Message = ctx.input()?;
    ctx.json(json!({"title":msg.title}))
}

fn post_with_status(name: &str, path: &str, status: u16, value: &'static str) -> Route {
    Route::post(name, path, title, title, move |_| async move {
        Response::json(status, json!({"title":value}))
    })
}

#[test]
fn a_submission_declares_one_post_outcome_besides_replay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let post = || post_with_status("pending", "/pending/", 202, "ready");
    for route in [
        post().created().accepted(),
        post().accepted().created(),
        Route::patch("patch", "/pending/", title, title, echo).accepted(),
    ] {
        let app = App::new("Invalid")
            .accounts(Accounts::username())
            .route(route);
        assert!(matches!(app.project(dir.path()), Err(Error::Schema(_))));
    }
    Ok(())
}

fn app() -> App {
    App::new("Contract")
        .accounts(Accounts::username())
        .mount(Resource::<Entry>::new().api("/items/"))
        .mount(Resource::<Entry>::new()
            .name("catalog.titles")
            .read_as::<Title>()
            .view(Route::list("bad_page", "/bad-page/", |view: ListView<Entry>| async move {
                view.json(json!({"items":[], "page":1}))
            }).public())
            .view(Route::list("bad_row", "/bad-row/", |view: ListView<Entry>| async move {
                view.json(Page {
                    items: vec![json!({"id":"1", "note":"internal text"})],
                    page:1, has_next:false,
                })
            }).public()))
        .route(Route::post("save", "/manual/", title, title, echo))
        .route(post_with_status("queue", "/queue/", 202, "ready").accepted())
        .route(post_with_status("undeclared", "/undeclared/", 202, "ready"))
        .route(post_with_status("wrong", "/wrong/", 201, "ready").accepted())
        .route(post_with_status("broken", "/broken/", 202, "secret data").accepted())
        .route(Route::patch("edit", "/manual/", title, title, echo))
        .route(Route::post(
            "normalized",
            "/normalized/",
            Form::new().field(Input::for_create(Entry::TITLE).trim()),
            title,
            echo,
        ))
        .route(Route::patch(
            "sparse",
            "/normalized/",
            Form::new()
                .field(Input::for_update(Entry::TITLE).trim())
                .field(Input::for_update(Entry::NOTE)),
            || json!({"type":"object"}),
            |mut ctx| async move {
                let values: Value = ctx.input()?;
                ctx.json(values)
            },
        ))
        .route(
            Route::get(
                "bad",
                "/bad/",
                || json!({"type":"string"}),
                |ctx| async move { ctx.json(42) },
            )
            .public(),
        )
        .route(
            Route::get("bad_type", "/bad-content/", title, |_| async move {
                Response::html(200, "internal text".into())
            })
            .public(),
        )
        .form(
            FormView::new(
                "check",
                Form::new().field(Input::for_create(Entry::TITLE)),
                title,
                |ctx, values| async move { ctx.json(json!({"title":values.text("title")?})) },
            )
            .api("/form/"),
        )
}

#[test]
fn published_model_inputs_use_the_same_key_and_text_bounds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = app().project(dir.path())?;
    let document = project.describe();
    let paths = &document["paths"];
    for path in ["/items/", "/form/", "/normalized/"] {
        let rule = &paths[path]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]
            ["title"];
        let validator = jsonschema::draft202012::new(rule).unwrap();
        assert!(validator.is_valid(&json!("봄")));
        assert!(!validator.is_valid(&json!("x\0y")));
    }
    let note = &paths["/items/"]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]
        ["note"];
    let validator = jsonschema::draft202012::new(note).unwrap();
    assert!(validator.is_valid(&Value::Null));
    assert!(!validator.is_valid(&json!("\0")));

    let get = &paths["/items/{id}/"]["get"];
    let path_key = get["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["in"] == "path" && v["name"] == "id")
        .unwrap();
    let output =
        &get["responses"]["200"]["content"]["application/json"]["schema"]["properties"]["id"];
    for key in [&path_key["schema"], output] {
        let validator = jsonschema::draft202012::new(key).unwrap();
        assert!(validator.is_valid(&json!(i64::MAX.to_string())));
        assert!(!validator.is_valid(&json!("9223372036854775808")));
    }
    Ok(())
}

#[tokio::test]
async fn all_json_paths_apply_their_published_input_and_response() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = app().project(dir.path())?;
    let spec = project.describe();
    let paths = &spec["paths"];
    for (path, method) in [
        ("/manual/", "post"),
        ("/manual/", "patch"),
        ("/form/", "post"),
        ("/items/", "post"),
    ] {
        let rule = &paths[path][method]["requestBody"]["content"]["application/json"]["schema"];
        assert_eq!(rule["properties"]["title"]["minLength"], 1);
        assert_eq!(rule["properties"]["title"]["maxLength"], 5);
        assert_eq!(rule["additionalProperties"], false);
    }
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.client();
    for path in ["/bad/", "/bad-content/", "/bad-page/", "/bad-row/"] {
        let response = client.get(path).await?.expect_status(500);
        assert_eq!(response.json()?["code"], "internal");
        assert!(!response.text()?.contains("internal text"));
    }
    let password = UuidKey::<()>::new_v4()?.to_string();
    app.auth()?.create_user("customer", &password).await?;
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":"customer","password":password}),
        )
        .await?
        .expect_status(200);
    let submission = json!({"title":"short"});
    let accepted = client
        .post_json("/queue/", submission.clone())
        .await?
        .expect_status(202);
    assert_eq!(accepted.json()?, json!({"title":"ready"}));
    for path in ["/undeclared/", "/wrong/", "/broken/"] {
        let error = client
            .post_json(path, submission.clone())
            .await?
            .expect_status(500);
        assert_eq!(error.json()?["code"], "internal");
        assert!(!error.text()?.contains("secret data"));
    }
    for (request, expected) in [
        (json!({"title":"short"}), 200),
        (json!({"title":"excess"}), 422),
        (json!({"title":""}), 422),
        (json!({"title":"short","memo":"extra"}), 422),
        (json!({}), 422),
        (json!({"title":1}), 422),
    ] {
        for response in [
            client.post_json("/manual/", request.clone()).await?,
            client.patch_json("/manual/", request.clone()).await?,
            client.post_json("/form/", request.clone()).await?,
        ] {
            let data = response.expect_status(expected).json()?;
            if expected == 200 {
                assert_eq!(data, request);
            } else {
                assert_eq!(data["code"], "validation_failed");
                if let Some(value @ ("" | "excess")) = request["title"].as_str() {
                    let error = &data["errors"][0];
                    assert_eq!(error["path"], json!(["title"]));
                    assert_eq!(
                        error["code"],
                        if value.is_empty() {
                            "blank"
                        } else {
                            "too_long"
                        }
                    );
                }
            }
        }
        let status = if request.get("memo").is_some() {
            403
        } else if expected == 200 {
            201
        } else {
            expected
        };
        let mut create = request;
        create["amount"] = "3".into();
        client
            .post_json("/items/", create)
            .await?
            .expect_status(status);
    }
    // The fifth Unicode scalar value takes four UTF-8 bytes.
    client
        .patch_json("/manual/", json!({"title":"다섯글자🌻"}))
        .await?
        .expect_status(200);
    let post = client
        .post_json("/normalized/", json!({"title":"  short  "}))
        .await?
        .expect_status(200);
    assert_eq!(post.json()?, json!({"title":"short"}));
    client
        .post_json("/normalized/", json!({"title":"  "}))
        .await?
        .expect_status(422);
    let patch = client
        .patch_json("/normalized/", json!({"note":null}))
        .await?
        .expect_status(200);
    assert_eq!(patch.json()?, json!({"note":null}));
    client
        .patch_json("/normalized/", json!({"note":"ok","amount":"1"}))
        .await?
        .expect_status(422);
    assert_eq!(
        paths["/normalized/"]["post"]["requestBody"]["content"]["application/json"]["schema"]["properties"]
            ["title"]["else"]["maxLength"],
        5
    );
    app.close().await;
    Ok(())
}

#[test]
fn inputs_from_columns_only_narrow_declared_limits() -> Result<()> {
    let create = Form::new()
        .field(Input::for_create(Entry::TITLE))
        .field(Input::for_create(Entry::AMOUNT));
    assert_eq!(
        create.encoded(b"title=title&amount=2")?.integer("amount")?,
        2
    );
    assert!(create.encoded(b"title=longer&amount=2").is_err());
    assert!(create.encoded(b"title=title&amount=-1").is_err());
    assert!(create.encoded(b"title=title").is_err());
    let patch = Form::new().field(Input::for_update(Entry::TITLE).max_len(3));
    assert!(patch.json(br#"{}"#)?.get("title").is_none());
    assert!(patch.json(br#"{"title":"long"}"#).is_err());
    for field in [
        Input::for_create(Entry::ID),
        Input::for_update(Entry::TITLE).nullable(),
        Input::for_create(Entry::TITLE).max_len(7),
        Input::for_update(Entry::AMOUNT).min(-1),
    ] {
        assert!(matches!(
            Form::new().field(field).schema(),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn post_input_must_allow_an_object_even_in_multipart_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let route = |input: Value| {
        Route::post(
            "batch",
            "/batch/",
            move || input,
            || json!({"type":"array"}),
            |mut ctx| async move {
                #[derive(Deserialize)]
                struct Batch {
                    entries: Vec<i64>,
                }
                let batch: Batch = ctx.input()?;
                ctx.json(batch.entries)
            },
        )
    };
    let reject = |app: App| {
        let result = app.accounts(Accounts::username()).project(dir.path());
        assert!(
            matches!(result, Err(Error::Schema(msg)) if msg.contains("batch") && msg.contains("JSON object"))
        );
    };
    for schema in [
        json!({"type":"array"}),
        json!({"type":"integer"}),
        json!({"type":["string","null"]}),
        json!(false),
        #[cfg(feature = "dto")]
        nuages::dto::request::<Vec<i64>>(),
    ] {
        reject(App::new("Invalid").route(route(schema)));
    }
    #[cfg(feature = "images")]
    reject(
        App::new("Invalid")
            .model::<Entry>()
            .command_images::<Entry>(ImageOptions::default())
            .route(route(json!({"type":"array"})).with_image()),
    );

    // An open schema may still match objects. Neither the response nor
    // nested fields are constrained to the top-level request type.
    for schema in [
        json!(true),
        json!({"type":["object","null"]}),
        json!({"$defs":{"batch":{"type":"object"}},"$ref":"#/$defs/batch"}),
    ] {
        App::new("Valid")
            .accounts(Accounts::username())
            .route(route(schema))
            .project(dir.path())?;
    }
    let project = App::new("Valid")
        .accounts(Accounts::username())
        .route(route(json!({
            "type":"object", "required":["entries"],
            "properties":{"entries":{"type":"array","items":{"type":"integer"}}}
        })))
        .project(dir.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.test_user("batch-reader").await?.login().await?;
    let response = client
        .post_json("/batch/", json!({"entries":[7,11]}))
        .await?;
    assert_eq!(response.expect_status(200).json()?, json!([7, 11]));
    app.close().await;
    Ok(())
}

#[test]
fn invalid_schemas_fail_before_serving_requests() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for route in [
        Route::post(
            "broken",
            "/test/",
            || json!({"type":"object","properties":{"title":{"maxLength":-1}}}),
            title,
            echo,
        ),
        Route::post(
            "broken",
            "/test/",
            title,
            || json!({"$ref":"https://example.invalid/unavailable"}),
            echo,
        ),
    ] {
        let result = App::new("Invalid")
            .accounts(Accounts::username())
            .route(route)
            .project(dir.path());
        assert!(matches!(result, Err(Error::Schema(msg)) if msg.contains("broken")));
    }
    Ok(())
}
