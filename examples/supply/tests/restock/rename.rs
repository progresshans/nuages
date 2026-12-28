//! Import a catalog whose storage still calls an externally visible SKU code.
use nuages::prelude::*;
use serde_json::{Value, json};
use std::{fs, path::Path, process};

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

#[derive(Model)]
#[model(name="supply.Purchase", table="supply_purchase", audit=Required)]
#[schema(fields(
    id,
    product(create_only),
    supplier,
    quantity,
    requester(fields(id, username)),
    status(read_only),
    version
))]
struct EarlierPurchase {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    product: Ref<EarlierProduct>,
    #[column(max_len = 120)]
    supplier: String,
    #[column(min = 1)]
    quantity: i64,
    #[column(from_actor, on_delete = Restrict)]
    requester: Ref<User>,
    #[column(max_len = 16, default = "pending")]
    status: String,
    version: Revision,
}

impl Policy for EarlierPurchase {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        managers_only(actor)
    }

    fn can_create(actor: &Actor) -> bool {
        EarlierProduct::can_create(actor)
    }
}

fn managers_only<M>(actor: Option<&Actor>) -> Filter<M> {
    if actor.is_some_and(EarlierProduct::can_create) {
        Filter::all()
    } else {
        Filter::none()
    }
}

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
                .read_as::<EarlierCard>(),
        )
        .mount(
            resource()
                .name("inventory.items")
                .api("/api/inventory/")
                .narrow(managers_only),
        )
        .mount(
            Resource::new()
                .name("purchasing.items")
                .api("/api/purchases/")
                .nested(
                    EarlierPurchase::PRODUCT,
                    resource().read_as::<EarlierCard>(),
                ),
        )
}

fn rename_sku(root: &Path, first: &Path, original: &[u8]) -> Result<()> {
    let cli = |args: &[&str]| {
        process::Command::new(env!("CARGO_BIN_EXE_supply"))
            .current_dir(root)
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
    assert_eq!(fs::read(first)?, original);
    run(&["plan"])?;
    run(&["apply"])?;
    run(&["status"])?;
    assert!(serde_json::from_slice::<Value>(&run(&["make", "--dry-run"])?)?.is_null());
    Ok(())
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
    // Purchase 1 points to Product 2. Resolving the product by the order's
    // own key would return a valid but unrelated item.
    writer
        .post_json(
            "/api/inventory/",
            json!({"name":"Notebook","sku":"N-10","on_hand":"2","reorder_at":"1"}),
        )
        .await?
        .expect_status(201);
    writer
        .post_json("/api/inventory/", create("P-10"))
        .await?
        .expect_status(201);
    let before = old
        .client()
        .get("/api/catalog/2/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(before, json!({"id":"2","sku":"P-10","name":"Pencil"}));
    let pending = writer
        .post_json(
            "/api/purchases/",
            json!({"product_id":"2","supplier":"Paper Mill","quantity":"12"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(pending["id"], "1");
    assert_eq!(pending["product"], before);
    assert_eq!(pending["requester"]["username"], "buyer");
    assert_eq!(pending["status"], "pending");
    let recorded = old.audit("purchasing.items", 1).await?;
    assert_eq!(recorded.len(), 1);
    drop(writer);
    old.close().await;

    rename_sku(root.path(), &first, &original)?;

    #[cfg(feature = "report-cache")]
    let site = supply::cached_app(nuages::Cache::memory("restock", 16)?);
    #[cfg(not(feature = "report-cache"))]
    let site = supply::app();
    let app = site.project(root.path())?.start().await?;
    for path in ["/api/catalog/?sku=P-10", "/api/v2/catalog/?q=Pencil"] {
        assert_eq!(
            app.client().get(path).await?.expect_status(200).json()?["items"],
            json!([before])
        );
    }
    assert_eq!(
        app.client()
            .get("/api/purchases/")
            .await?
            .expect_status(200)
            .json()?["items"],
        json!([])
    );
    // A manager needs both model grants for DELETE. Exercise the database
    // restriction with an authorized caller, before completing the order.
    for grant in [Permission::View, Permission::Delete] {
        app.auth()?
            .set_permission("buyers", &grant.for_model::<EarlierProduct>(), true)
            .await?;
    }
    let mut staff = super::login(&app, "buyer", &password).await?;
    let saved = staff
        .get("/api/purchases/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(saved, pending);
    let blocked = staff
        .delete("/api/inventory/2/?version=1")
        .await?
        .expect_status(409)
        .json()?;
    assert_eq!(blocked["code"], "constraint");
    let approved = staff
        .post_json("/api/purchases/1/approve/", json!({"version":1}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(approved["product"], before);
    assert_eq!(approved["status"], "approved");
    let events = app.audit("purchasing.items", 1).await?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].request_id, recorded[0].request_id);
    assert_eq!(events[0].actor_id, buyer.id.to_string());
    assert_eq!(events[1].action, "supply.approve");
    let row = staff
        .get("/api/inventory/2/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(row["on_hand"], "7");
    assert_eq!(row["reorder_at"], "3");
    assert_eq!(row["version"], 1);
    let history = "/api/inventory/2/movements/";
    let opening = staff.get(history).await?.expect_status(200).json()?;
    assert_eq!(opening["on_hand"], "7");
    assert_eq!(opening["items"], json!([]));
    staff
        .patch_json("/api/inventory/2/", json!({"version":1,"on_hand":"10"}))
        .await?
        .expect_status(200);
    let moved = staff.get(history).await?.expect_status(200).json()?;
    assert_eq!(moved["items"].as_array().unwrap().len(), 1);
    assert_eq!(moved["items"][0]["delta"], "3");
    let added = staff
        .post_json("/api/inventory/", create("P-11"))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(added["id"], "3");
    assert_eq!(added["sku"], "P-11");
    staff
        .post_json("/api/inventory/", create("P-10"))
        .await?
        .expect_status(409);
    app.close().await;
    Ok(())
}
