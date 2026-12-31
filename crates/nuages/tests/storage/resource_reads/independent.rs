//! An HTTP surface can apply a policy without disabling trusted ORM code.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name = "inventory.Product", table = "independent_product")]
#[schema(fields(id, name, listed))]
struct Product {
    id: Key<Self>,
    name: String,
    #[column(default = true)]
    listed: bool,
    #[column(private)]
    cost: Option<i64>,
}

impl Policy for Product {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::LISTED.eq(true)
    }

    fn can_create(_: &Actor) -> bool {
        true
    }
}

fn inventory() -> App {
    App::new("Inventory")
        .accounts(Accounts::username())
        .model::<Product>()
}

#[tokio::test]
async fn preserve_existing_storage_and_log_only_explicit_requests() -> Result<()> {
    let root = tempfile::tempdir()?;
    let existing = inventory().project(root.path())?;
    existing.migrations().make()?;
    existing.migration_command("apply").await?;
    let app = existing.start().await?;
    let hidden = app
        .scope(Product::create([
            Product::NAME.set("Draft".into()),
            Product::LISTED.set(false),
            Product::COST.set(Some(450)),
        ]))
        .await?;
    app.close().await;

    let project = inventory()
        .resource(
            Resource::<Product>::new()
                .name("inventory.catalog")
                .api("/catalog/"),
        )
        .project(root.path())?;
    assert!(project.migrations().make()?.is_none());
    let access = project.access_plan();
    let plan = &access[<Product as Model>::NAME];
    assert!(plan.direct && plan.mounted && !plan.audit_required);
    let app = project.start().await?;
    assert_eq!(app.scope(Product::get(hidden.id)).await?.cost, Some(450));
    assert_eq!(app.scope(Product::count()).await?, 1);
    let mut tx = app.snapshot().await?;
    let mut visible = tx.resource::<Product>("inventory.catalog")?;
    assert_eq!(visible.count().await?, 0);
    assert!(matches!(visible.get(hidden.id).await, Err(Error::NotFound)));
    tx.commit().await?;
    app.client()
        .get(&format!("/catalog/{}/", hidden.id))
        .await?
        .expect_status(404);
    app.close().await;

    let project = inventory()
        .resource(
            Resource::<Product>::new()
                .name("inventory.catalog")
                .api("/catalog/"),
        )
        .resource(
            Resource::<Product>::new()
                .name("inventory.editor")
                .api("/editor/")
                .audit(),
        )
        .project(root.path())?;
    assert!(project.has_direct_access::<Product>());
    // The first audited endpoint needs the shared effects ledger.
    assert!(project.migrations().make()?.is_some());
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut client = app.test_user("seller").await?.login().await?;
    for (name, count) in [("catalog", 0), ("editor", 1)] {
        let object = client
            .post_json(&format!("/{name}/"), json!({"name":name}))
            .await?
            .expect_status(201)
            .json()?;
        let id: Key<Product> = object["id"].as_str().unwrap().parse()?;
        assert_eq!(app.scope(Product::get(id)).await?.name, name);
        assert_eq!(
            app.audit_key::<Product>(&format!("inventory.{name}"), id)
                .await?
                .len(),
            count
        );
        assert!(object.get("cost").is_none());
    }
    assert_eq!(app.scope(Product::count()).await?, 3);
    app.close().await;
    Ok(())
}

#[test]
fn protection_is_independent_of_declaration_order() -> Result<()> {
    let root = tempfile::tempdir()?;
    let protected = || {
        Resource::<Product>::new()
            .name("inventory.private")
            .api("/private/")
    };
    let visible = || {
        Resource::<Product>::new()
            .name("inventory.public")
            .api("/public/")
    };
    for app in [
        inventory().resource(visible()).mount(protected()),
        inventory().mount(protected()).resource(visible()),
    ] {
        assert!(!app.project(root.path())?.has_direct_access::<Product>());
    }
    #[derive(Model)]
    #[model(name = "inventory.Record", table = "independent_record", audit = Required)]
    #[schema(fields(id, label))]
    struct Record {
        id: Key<Self>,
        label: String,
    }
    impl Policy for Record {}
    let project = inventory()
        .resource(Resource::<Record>::new().api("/record/"))
        .project(root.path())?;
    let access = project.access_plan();
    assert!(access[Record::NAME].audit_required);
    assert!(!project.has_direct_access::<Record>());
    Ok(())
}
