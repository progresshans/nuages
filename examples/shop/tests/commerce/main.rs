//! Exercise the same app, handlers, storage and business commands on each DB.
#[path = "../../../../crates/nuages/tests/support/phase.rs"]
mod phase;
use phase::phase;
mod approval;
mod checkout;
mod concurrency;
mod delivery;
#[path = "../../../../crates/nuages/tests/support/isolated.rs"]
mod isolated;
mod isolation;
mod membership;
mod spending;
mod upgrade;
mod workload;

use nuages::{
    Client,
    data::{FillKind, MigrationDecision},
    prelude::*,
};
use shop_app::{catalog, models::*};

const ORIGIN: &str = "http://127.0.0.1:8000";

struct Fixture {
    org: Key<Organization>,
    buyer: Key<User>,
    peer: Key<User>,
    notebook: Key<Product>,
    pen: Key<Product>,
}

impl Fixture {
    async fn seed(app: &Application, password: &str) -> Result<Self> {
        let buyer = app.auth()?.create_user("buyer", password).await?;
        let peer = app.auth()?.create_user("peer", password).await?;
        let first = catalog::seed(app, "buyer").await?;
        let second = catalog::seed(app, "peer").await?;
        assert_eq!(first.organization_id, second.organization_id);
        assert_eq!(first.product_ids, second.product_ids);
        Ok(Self {
            org: first.organization_id,
            buyer: buyer.key_for().ok_or(Error::Internal)?,
            peer: peer.key_for().ok_or(Error::Internal)?,
            notebook: first.product_ids[0],
            pen: first.product_ids[1],
        })
    }

    async fn tx(&self, app: &Application) -> Result<Transaction> {
        let mut tx = app.transaction().await?;
        tx.scope(self.org)?;
        Ok(tx)
    }

    async fn stock(&self, app: &Application, id: Key<Product>) -> Result<i64> {
        let mut tx = self.tx(app).await?;
        let value = tx.get(&QuerySet::new(Filter::all()), id).await?.stock;
        tx.rollback().await?;
        Ok(value)
    }

    async fn counts(&self, app: &Application) -> Result<(i64, i64)> {
        let mut tx = self.tx(app).await?;
        let purchases = tx.count(&QuerySet::<Purchase>::new(Filter::all())).await?;
        let lines = tx.count(&QuerySet::<Line>::new(Filter::all())).await?;
        tx.rollback().await?;
        Ok((purchases, lines))
    }
}

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut browser = app.client();
    browser
        .post_json(
            "/api/auth/login/",
            serde_json::json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(browser)
}

fn product(code: &str, stock: i64, price: i64, currency: &str) -> Vec<Assignment<Product>> {
    vec![
        Product::CODE.set(code.into()),
        Product::NAME.set(code.into()),
        Product::CATEGORY.set(None),
        Product::STOCK.set(stock),
        Product::PRICE_MINOR.set(price),
        Product::CURRENCY.set(currency.into()),
    ]
}

async fn exercise(database: Option<&str>) -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(32).tempdir()?;
    let password = root
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::Internal)?;
    let previous = phase(|| upgrade::previous(root.path(), database, password)).await?;
    let configured = |app: App| {
        let app = app.origin(ORIGIN);
        if let Some(url) = database {
            app.database_url(url)
        } else {
            app
        }
    };
    let original = configured(shop_app::app()).project(root.path())?.describe();
    assert!(
        original["paths"]
            .get("/api/organizations/{org}/order-requests/")
            .is_none()
    );
    let project = configured(shop_app::with_order_requests()).project(root.path())?;
    let expanded = project.describe();
    for path in [
        "/api/organizations/{org}/orders/",
        "/api/organizations/{org}/orders/{id}/",
    ] {
        assert_eq!(original["paths"][path], expanded["paths"][path]);
    }
    // Only this fixture's old contract guarantees one item per link.
    let draft = project.migrations().review_draft()?;
    assert!(draft.blocker.is_some());
    assert!(matches!(draft.decisions.as_slice(),
        [MigrationDecision::Fill { model, field, kind: FillKind::Integer, minimum: Some(1), has_default: false, .. }]
        if model == "shop.Line" && field == "quantity"));
    assert!(project.migrations().preview().is_err());
    project
        .migrations()
        .make_with(&[Upgrade::fill_integer::<Line>("quantity", 1)])?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    phase(|| upgrade::check(&app, previous, password)).await?;
    let fixture = phase(|| Fixture::seed(&app, password)).await?;
    let mut buyer = login(&app, "buyer", password).await?;
    let mut peer = login(&app, "peer", password).await?;
    let (annex, foreign) =
        phase(|| isolation::check(&app, &fixture, &mut buyer, &mut peer)).await?;
    let saved =
        phase(|| checkout::check(&app, &fixture, &mut buyer, &mut peer, annex, foreign)).await?;
    phase(|| concurrency::check(&app, &fixture)).await?;
    let operator = phase(|| delivery::seed(&app, fixture.org)).await?;
    app.close().await;

    #[cfg(feature = "sqlite")]
    if database.is_none() {
        use std::process::Command;
        let run = |args: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_shop"))
                .current_dir(root.path())
                .args(args)
                .env_remove("DATABASE_URL")
                .env_remove("NUAGES_ORIGIN")
                .env_remove("SHOP_CARRIER_ORG")
                .env_remove("SHOP_CARRIER_USER")
                .env_remove("SHOP_CARRIER_KEY")
                .output()
        };
        let help = run(&["app", "--help"])?;
        assert!(help.status.success());
        let help = String::from_utf8_lossy(&help.stdout);
        for name in ["seed", "seed-approver", "seed-carrier"] {
            assert!(help.contains(&format!("app {name} <username>")));
        }
        let incomplete = run(&["app", "seed"])?;
        assert!(!incomplete.status.success() && incomplete.stdout.is_empty());
        assert!(String::from_utf8_lossy(&incomplete.stderr).contains("app seed <username>"));
        let missing = run(&["app", "seed", "missing-operator"])?;
        assert!(!missing.status.success() && missing.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&missing.stderr).contains("missing-operator"));
        // Repeating setup must preserve the membership, stock and previous receipt.
        for args in [&["app", "seed", "buyer"][..], &["seed", "buyer"]] {
            let output = run(args)?;
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let buyer: serde_json::Value = serde_json::from_slice(&output.stdout)?;
            assert_eq!(buyer["organization_id"], serde_json::json!(fixture.org));
        }
    }

    // Replay the durable receipt after the original response and process
    // are gone. A price change and later orders must not alter the result.
    let definition = shop_app::delivery::with_carrier(
        configured(shop_app::with_order_requests()),
        fixture.org,
        operator,
        delivery::TEST_KEY,
    );
    let project = definition.project(root.path())?;
    project.migration_command("apply").await?;
    let reopened = project.start().await?;
    let mut buyer = login(&reopened, "buyer", password).await?;
    phase(|| saved.replay(&reopened, &fixture, &mut buyer)).await?;
    phase(|| delivery::receive(&reopened, &fixture, saved.id, &mut buyer)).await?;
    phase(|| approval::check(&reopened, &fixture, &mut buyer, annex, foreign, password)).await?;
    phase(|| spending::check(&reopened, &fixture, &mut buyer, annex, password)).await?;
    phase(|| concurrency::http_race(&reopened)).await?;
    #[cfg(feature = "html")]
    phase(|| checkout::browser::submit_and_replay(&reopened)).await?;
    reopened.close().await;
    let worker = project.start().await?;
    phase(|| delivery::recover(&worker, &fixture, saved.id, password)).await?;
    worker.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn shop_on_project_sqlite() -> Result<()> {
    exercise(None).await
}

#[tokio::test]
#[ignore = "use ./db test with NUAGES_TEST_ENGINE and its disposable DATABASE_URL"]
async fn shop_on_isolated_database() -> Result<()> {
    exercise(Some(&isolated::database_url()?)).await
}
