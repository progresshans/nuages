//! Import a catalog whose storage still calls an externally visible SKU code.
use nuages::prelude::*;
use serde_json::{Value, json};
use std::{fs, process};

#[derive(Model)]
#[model(name="supply.Product", table="supply_product", audit=Required)]
#[schema(fields(id, name, code(create_only), on_hand, reorder_at, version))]
struct EarlierProduct {
    id: Key<Self>,
    #[column(max_len = 120)]
    name: String,
    #[column(unique, max_len = 40)]
    code: String,
    #[column(min = 0)]
    on_hand: i64,
    #[column(min = 0)]
    reorder_at: i64,
    version: Revision,
}

impl Policy for EarlierProduct {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }

    fn can_create(actor: &Actor) -> bool {
        actor.is_staff() && actor.can("supply.manage")
    }
}

schema!(EarlierCard for EarlierProduct, fields(id, code, name), read_only);

fn legacy() -> App {
    let resource = || {
        Resource::<EarlierProduct>::new().with_schema(
            Schema::new().field(EarlierProduct::CODE, FieldOptions::new().alias("sku")),
        )
    };
    App::new("Supply")
        .accounts(Accounts::username().signup().password_confirmation())
        .mount(
            resource()
                .name("catalog.items")
                .api("/api/catalog/")
                .schema::<EarlierCard>(),
        )
        .mount(
            resource()
                .name("inventory.items")
                .api("/api/inventory/")
                .narrow(|actor| {
                    if actor.is_some_and(EarlierProduct::can_create) {
                        Filter::all()
                    } else {
                        Filter::none()
                    }
                }),
        )
}

#[tokio::test]
async fn supply_cli_moves_unique_code_to_sku_without_changing_the_catalog() -> Result<()> {
    let root = tempfile::tempdir()?;
    let previous = legacy().project(root.path())?;
    let first = previous.migrations().make()?.unwrap();
    let original = fs::read(&first)?;
    previous.migration_command("apply").await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let create = |sku| json!({"name":"Pencil","sku":sku,"on_hand":"7","reorder_at":"3"});
    let old = previous.start().await?;
    let buyer = old.auth()?.create_user("buyer", &password).await?;
    old.auth()?
        .provision_staff(buyer.id, "buyers", "supply.manage")
        .await?;
    let mut writer = super::login(&old, "buyer", &password).await?;
    writer
        .post_json("/api/inventory/", create("P-10"))
        .await?
        .expect_status(201);
    let before = old
        .client()
        .get("/api/catalog/")
        .await?
        .expect_status(200)
        .json()?["items"]
        .clone();
    assert_eq!(before, json!([{"id":"1","sku":"P-10","name":"Pencil"}]));
    drop(writer);
    old.close().await;

    let cli = |args: &[&str]| {
        process::Command::new(env!("CARGO_BIN_EXE_supply"))
            .current_dir(root.path())
            .env_remove("DATABASE_URL")
            .env_remove("NUAGES_ORIGIN")
            .arg("migrations")
            .args(args)
            .output()
    };
    let run = |args: &[&str]| -> Result<Vec<u8>> {
        let output = cli(args)?;
        assert!(
            output.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(output.stdout)
    };
    assert!(!cli(&["make"])?.status.success());
    let args = [
        "make",
        "--rename",
        "supply.Product",
        "code",
        "sku",
        "--dry-run",
    ];
    let preview: Value = serde_json::from_slice(&run(&args)?)?;
    assert!(preview["changes"].as_array().unwrap().contains(
        &json!({"op":"rename_column","model":"supply.Product","from":"code","to":"sku"})
    ));
    assert_eq!(fs::read_dir(first.parent().unwrap())?.count(), 1);
    run(&args[..5])?;
    assert!(!cli(&args)?.status.success());
    assert_eq!(fs::read(&first)?, original);
    run(&["plan"])?;
    run(&["apply"])?;
    run(&["status"])?;
    assert!(serde_json::from_slice::<Value>(&run(&["make", "--dry-run"])?)?.is_null());

    #[cfg(feature = "report-cache")]
    let site = supply::cached_app(nuages::Cache::memory("restock", 16)?);
    #[cfg(not(feature = "report-cache"))]
    let site = supply::app();
    let app = site.project(root.path())?.start().await?;
    for path in ["/api/catalog/?sku=P-10", "/api/v2/catalog/?q=Pencil"] {
        assert_eq!(
            app.client().get(path).await?.expect_status(200).json()?["items"],
            before
        );
    }
    let mut staff = super::login(&app, "buyer", &password).await?;
    let row = staff
        .get("/api/inventory/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(row["on_hand"], "7");
    assert_eq!(row["reorder_at"], "3");
    assert_eq!(row["version"], 1);
    staff
        .post_json("/api/inventory/", create("P-10"))
        .await?
        .expect_status(409);
    let added = staff
        .post_json("/api/inventory/", create("P-11"))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(added["id"], "2");
    assert_eq!(added["sku"], "P-11");
    app.close().await;
    Ok(())
}
