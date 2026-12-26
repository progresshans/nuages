//! A single set of inputs crosses a generated resource, FormView and
//! manually written POST/PATCH handlers. None relies on Serde length checks.
use nuages::prelude::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "catalog.Entry", table = "catalog_entry")]
#[schema(fields(id, title, amount, version))]
struct Entry {
    id: Key<Self>,
    #[column(max_len = 5)]
    title: String,
    #[column(min = 0)]
    amount: i64,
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

#[derive(Deserialize)]
struct Message {
    title: String,
}

fn title() -> Value {
    json!({"type":"object","properties":{"title":{"type":"string","minLength":1,"maxLength":5}},
        "additionalProperties":false,"required":["title"]})
}

async fn echo(mut ctx: Context) -> Result<Response> {
    let msg: Message = ctx.input()?;
    ctx.json(json!({"title":msg.title}))
}

fn app() -> App {
    App::new("Contract")
        .accounts(Accounts::username())
        .mount(Resource::<Entry>::new().api("/items/"))
        .route(Route::post("save", "/manual/", title, title, echo))
        .route(Route::patch("edit", "/manual/", title, title, echo))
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
                Form::new().field(Input::text("title").max_len(5).required()),
                title,
                |ctx, values| async move { ctx.json(json!({"title":values.text("title")?})) },
            )
            .api("/form/"),
        )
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
    for path in ["/bad/", "/bad-content/"] {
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
