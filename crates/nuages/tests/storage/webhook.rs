//! The provider verifier sees original bytes. The business handler receives
//! typed data and an authorized, borrowed service command.
use nuages::prelude::*;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

const PATH: &str = "/hooks/carrier/";
const PROOF: &[&str] = &["X-Provider-Signature", "X-Provider-Time"];
const SIGNED: [(&str, &str); 3] = [
    ("content-type", "application/json"),
    ("x-provider-signature", "fixture"),
    ("x-provider-time", "now"),
];
const ORIGINAL: &[u8] = br#"{ "reference" : "delivery" }"#;

#[derive(Model)]
#[model(name = "carrier.Receipt", table = "carrier_receipt")]
struct Receipt {
    id: Key<Self>,
    reference: String,
    #[column(on_delete = Restrict)]
    operator: Ref<User>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delivery {
    reference: String,
}

// A transport fixture. The Shop application owns the provider's actual
// signature format and freshness checks.
fn verifier(request: WebhookRequest<'_>) -> Result<()> {
    if request.header("X-PROVIDER-Time")? != "now" {
        return Err(Error::Forbidden);
    }
    match request.header("x-provider-signature")? {
        "fixture" => Ok(()),
        "original" if request.body() == ORIGINAL => Ok(()),
        _ => Err(Error::Forbidden),
    }
}

fn delivery(hook: Webhook) -> Route {
    Route::webhook(
        "carrier.delivery",
        PATH,
        hook,
        || {
            json!({
                "type":"object",
                "properties":{"reference":{"type":"string"}},
                "required":["reference"],"additionalProperties":false
            })
        },
        |cmd, delivery: Delivery| {
            Box::pin(async move {
                if !cmd.actor().can("carrier.receive") {
                    return Err(Error::Forbidden);
                }
                let user = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
                let receipt = cmd
                    .insert(vec![
                        Receipt::REFERENCE.set(delivery.reference),
                        Receipt::OPERATOR.set(Ref::new(user)),
                    ])
                    .await?;
                cmd.record(receipt.id, "received", &["reference"], 1, false)
                    .await?;
                match receipt.reference.as_str() {
                    "reject" => return Err(Error::Conflict("refused")),
                    "delay" => tokio::time::sleep(Duration::from_secs(2)).await,
                    _ => {}
                }
                Ok(())
            })
        },
    )
    .body_limit(80)
    .read_timeout(Duration::from_secs(2))
}

fn site() -> App {
    App::new("Courier")
        .accounts(Accounts::username())
        .api_only()
        .model::<Receipt>()
}

#[test]
fn webhook_declarations_require_an_exclusive_authentication_mode() -> Result<()> {
    let root = tempfile::tempdir()?;
    let operator = Key::<User>::new(1)?;
    let route = || delivery(Webhook::new(operator, PROOF, verifier));
    for invalid in [
        site().route(route()),
        site().commands().route(route().public()),
        site().commands().route(route().api_token()),
        site().commands().route(route().created()),
        site().commands().route(route().accepted()),
        site().commands().route(route().query("account")),
        site().commands().route(route().header("X-Client-Version")),
        site()
            .commands()
            .route(route().rate_limit(1, Duration::from_secs(1))),
        site().commands().route(route()).cors(
            "https://example.test",
            &["carrier.delivery"],
            &["content-type", "x-csrf-token"],
        ),
        site()
            .commands()
            .route(delivery(Webhook::new(operator, &[], verifier))),
        site().commands().route(delivery(Webhook::new(
            operator,
            &["X-Proof", "x-proof"],
            verifier,
        ))),
        site().commands().route(delivery(Webhook::new(
            operator,
            &["authorization"],
            verifier,
        ))),
        site().commands().route(delivery(
            Webhook::new(operator, PROOF, verifier).command_timeout(Duration::ZERO),
        )),
    ] {
        assert!(matches!(
            invalid.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn provider_authentication_precedes_json_and_only_a_committed_command_is_acknowledged()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let operator = Key::<User>::new(1)?;
    let app = site().commands().route(delivery(
        Webhook::new(operator, PROOF, verifier).command_timeout(Duration::from_millis(250)),
    ));
    let project = app.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let account = app.test_user("carrier").await?;
    assert_eq!(account.public_id(), ObjectId::from(operator));
    let auth = app.auth()?;
    auth.set_membership(account.id(), "carriers", true).await?;
    auth.set_permission("carriers", "carrier.receive", true)
        .await?;
    let mut client = app.client();
    let spec = client
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let post = &spec["paths"][PATH]["post"];
    assert_eq!(post["security"], json!([{"webhook.carrier.delivery":[]}]));
    assert_eq!(
        spec["components"]["securitySchemes"]["webhook.carrier.delivery"]["name"],
        PROOF[0]
    );
    assert_eq!(post["parameters"].as_array().unwrap().len(), 1);
    assert_eq!(post["parameters"][0]["name"], PROOF[1]);
    assert_eq!(post["parameters"][0]["required"], true);
    assert!(post["responses"].get("204").is_some());
    assert!(post["responses"].get("201").is_none());

    // A failed verifier must not expose the JSON grammar or DTO checks.
    let mut exact = SIGNED;
    exact[1].1 = "original";
    for body in [b"bad".as_slice(), br#"{"reference":"delivery"}"#] {
        client
            .raw("POST", PATH, &exact, body)
            .await?
            .expect_status(403);
    }
    client
        .raw("POST", PATH, &SIGNED, b"bad")
        .await?
        .expect_status(400);
    client
        .raw(
            "POST",
            PATH,
            &SIGNED,
            br#"{"reference":"a","reference":"b"}"#,
        )
        .await?
        .expect_status(400);
    client
        .raw("POST", PATH, &SIGNED, b"{}")
        .await?
        .expect_status(422);
    client
        .raw("POST", PATH, &SIGNED, &[b' '; 81])
        .await?
        .expect_status(413);
    client
        .raw("POST", PATH, &SIGNED[..2], ORIGINAL)
        .await?
        .expect_status(403);
    let mut plain = SIGNED;
    plain[0].1 = "text/plain";
    client
        .raw("POST", PATH, &plain, ORIGINAL)
        .await?
        .expect_status(415);
    for (name, value, status) in [
        ("x-provider-signature", "fixture", 400),
        ("X-Provider-Time", "now", 400),
        ("content-encoding", "gzip", 415),
        ("cookie", "name=value", 403),
        ("origin", "http://127.0.0.1:8000", 403),
        ("authorization", "Bearer unused", 403),
        ("x-csrf-token", "unused", 403),
    ] {
        let mut headers = SIGNED.to_vec();
        headers.push((name, value));
        client
            .raw("POST", PATH, &headers, ORIGINAL)
            .await?
            .expect_status(status);
    }
    client
        .raw("POST", "/hooks/carrier/?lang=en", &SIGNED, ORIGINAL)
        .await?
        .expect_status(400);
    for (name, status) in [("reject", 409), ("delay", 408)] {
        let payload = serde_json::to_vec(&json!({"reference":name}))?;
        client
            .raw("POST", PATH, &SIGNED, &payload)
            .await?
            .expect_status(status);
    }
    assert_eq!(app.transaction().await?.count(&Receipt::query()).await?, 0);
    assert!(app.audit(Receipt::NAME, 1).await?.is_empty());

    let ack = client
        .raw("POST", PATH, &exact, ORIGINAL)
        .await?
        .expect_status(204);
    assert!(ack.bytes().is_empty() && ack.header("set-cookie").is_none());
    let receipt = app.transaction().await?.one(&Receipt::query()).await?;
    assert_eq!(receipt.operator.id(), operator);
    assert_eq!(receipt.reference, "delivery");
    let audit = app.audit_key(Receipt::NAME, receipt.id).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(
        ack.header("x-request-id"),
        Some(audit[0].request_id.as_str())
    );
    assert_eq!(audit[0].actor_id, account.public_id().to_string());
    auth.set_permission("carriers", "carrier.receive", false)
        .await?;
    client
        .raw("POST", PATH, &exact, ORIGINAL)
        .await?
        .expect_status(403);
    assert_eq!(app.transaction().await?.count(&Receipt::query()).await?, 1);
    app.close().await;
    Ok(())
}
