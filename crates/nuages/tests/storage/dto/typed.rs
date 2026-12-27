use super::Order;
use nuages::{
    dto::{self, Creation},
    prelude::*,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Quantity {
    quantity: u32,
}

async fn change(_: Context, body: Quantity) -> Result<Quantity> {
    Ok(body)
}

#[tokio::test]
async fn handlers_preserve_wire_schemas_validation_and_replay_status() -> Result<()> {
    let root = tempfile::tempdir()?;
    let seen = AtomicBool::new(false);
    let project = App::new("Orders")
        .accounts(Accounts::username())
        .route(Route::get_typed("page", "/page/", |ctx| async move { ctx.page() }).paged())
        .route(
            Route::get_typed("quantities", "/quantities/", |ctx| async move {
                let page = ctx.page()?;
                Ok(Page {
                    items: vec![Quantity { quantity: 7 }],
                    page,
                    has_next: page == 1,
                })
            })
            .paged(),
        )
        .route(Route::get_typed(
            "invalid_page",
            "/invalid-page/",
            |_| async {
                Ok(Page::<Quantity> {
                    items: vec![],
                    page: 0,
                    has_next: false,
                })
            },
        ))
        .route(Route::create_typed(
            "submit",
            "/orders/",
            move |_, mut order: Order| {
                let replay = seen.swap(true, Ordering::Relaxed);
                async move {
                    order.total = "25".into();
                    Ok(if replay {
                        Creation::Replayed(order)
                    } else {
                        Creation::Created(order)
                    })
                }
            },
        ))
        .route(Route::post_typed(
            "bad",
            "/bad/",
            |_, mut order: Order| async move {
                order.total = "private-output".into();
                Ok(order)
            },
        ))
        .route(Route::patch_typed("edit", "/lines/", change))
        .route(Route::put_replace_typed("replace", "/lines/", change))
        .project(root.path())?;
    let paths = &project.describe()["paths"];
    let output =
        &paths["/quantities/"]["get"]["responses"]["200"]["content"]["application/json"]["schema"];
    assert_eq!(*output, dto::response::<Page<Quantity>>());
    let submit = &paths["/orders/"]["post"];
    assert_eq!(
        submit["requestBody"]["content"]["application/json"]["schema"],
        dto::request::<Order>()
    );
    for status in ["200", "201"] {
        assert_eq!(
            submit["responses"][status]["content"]["application/json"]["schema"],
            dto::response::<Order>()
        );
    }
    assert!(paths["/bad/"]["post"]["responses"].get("201").is_none());
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    app.client().get("/page/").await?.expect_status(401);
    let mut client = app.test_user("buyer").await?.login().await?;
    assert_eq!(
        client
            .get("/page/?page=2")
            .await?
            .expect_status(200)
            .json()?,
        2
    );

    client.get("/quantities/?page=0").await?.expect_status(400);
    let quantities = client
        .get("/quantities/?page=2")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        quantities,
        json!({"items":[{"quantity":7}], "page":2, "has_next":false})
    );
    assert!(
        jsonschema::draft202012::new(output)
            .unwrap()
            .is_valid(&quantities)
    );
    client.get("/invalid-page/").await?.expect_status(500);

    let input = json!({
        "lines":[{"product":"9007199254740993","price":"12.5","quantity":"2"}],
        "requested":"2028-02-29", "checkout_note":"private-input"
    });
    let mut invalid = input.clone();
    invalid["lines"][0]["quantity"] = json!("0");
    let result = client
        .post_json("/orders/", invalid)
        .await?
        .expect_status(422);
    assert_eq!(
        result.json()?["errors"][0]["path"],
        json!(["lines", "0", "quantity"])
    );
    let mut invalid = input.clone();
    invalid["requested"] = json!("2027-02-29");
    let result = client
        .post_json("/orders/", invalid)
        .await?
        .expect_status(422);
    assert_eq!(result.json()?["errors"][0]["path"], json!(["requested"]));
    assert_eq!(result.json()?["errors"][0]["code"], "invalid_input");
    assert!(!result.text()?.contains("2027-02-29"));

    // Neither invalid request reached the command. Only the DTO is serialized.
    for status in [201, 200] {
        let saved = client
            .post_json("/orders/", input.clone())
            .await?
            .expect_status(status);
        assert_eq!(
            saved.json()?,
            json!({
                "lines":[{"product":"9007199254740993","price":"12.50","quantity":"2"}],
                "received":"2028-02-29", "urgent":false, "total":"25"
            })
        );
    }
    let error = client.post_json("/bad/", input).await?.expect_status(500);
    assert!(!error.text()?.contains("private-output"));
    let body = json!({"quantity":7});
    assert_eq!(
        client
            .patch_json("/lines/", body.clone())
            .await?
            .expect_status(200)
            .json()?,
        body
    );
    assert_eq!(
        client
            .put_json("/lines/", body.clone())
            .await?
            .expect_status(200)
            .json()?,
        body
    );
    client
        .put_json("/lines/", json!({}))
        .await?
        .expect_status(422);
    app.close().await;
    Ok(())
}
