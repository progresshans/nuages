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

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        actor.can("inventory.edit") && matches!(action, Action::Edit | Action::Delete)
    }
}

#[derive(Model)]
#[model(name = "inventory.Record", table = "independent_record", audit = Required)]
#[schema(fields(id, label))]
struct Record {
    id: Key<Self>,
    label: String,
}

impl Policy for Record {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(Self::can_create) {
            Filter::all()
        } else {
            Filter::none()
        }
    }

    fn can_create(actor: &Actor) -> bool {
        actor.can("inventory.edit")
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
    assert!(plan.direct && plan.mounted && !plan.audit_required && !plan.staff_permissions);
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
    let project = inventory()
        .resource(Resource::<Record>::new().api("/record/"))
        .project(root.path())?;
    let access = project.access_plan();
    assert!(access[Record::NAME].audit_required);
    assert!(!project.has_direct_access::<Record>());
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn staff_and_api_writes_keep_their_own_permissions_and_history_across_a_restart() -> Result<()>
{
    use Permission::*;
    fn staff(site: &mut AdminSite) {
        site.register::<Product>();
        site.register::<Record>();
    }
    fn endpoints(app: App) -> App {
        app.model::<Product>()
            .resource(
                Resource::<Product>::new()
                    .name("inventory.catalog")
                    .api("/catalog/"),
            )
            .resource(
                Resource::<Record>::new()
                    .name("inventory.records")
                    .api("/records/"),
            )
    }
    async fn login(app: &Application, username: &str, password: &str) -> Result<nuages::Client> {
        let mut client = app.client();
        client
            .post_json(
                "/api/auth/login/",
                json!({ "username": username, "password": password }),
            )
            .await?
            .expect_status(200);
        Ok(client)
    }
    let dir = tempfile::tempdir()?;
    let inventory = || App::new("Inventory").accounts(Accounts::username());
    let project = endpoints(inventory()).admin(staff).project(dir.path())?;
    let plan = project.access_plan();
    let product = &plan[<Product as Model>::NAME];
    assert!(product.direct && product.staff_permissions && !product.audit_required);
    assert_eq!(product.reports, ["inventory.catalog"]);
    let record = &plan[Record::NAME];
    assert!(!record.direct && record.staff_permissions && record.audit_required);
    assert_eq!(record.reports, ["inventory.records"]);
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let auth = app.auth()?;
    let seller = auth.create_user("seller", &password).await?;
    auth.provision_staff(seller.id, "catalog_editors", "inventory.edit")
        .await?;
    let operator = auth.create_user("operator", &password).await?;
    auth.set_staff(operator.id, true).await?;
    auth.set_model_permissions::<Product>(operator.id, &[View, Change])
        .await?;
    auth.set_model_permissions::<Record>(operator.id, &[View, Delete])
        .await?;
    let mut api = login(&app, "seller", &password).await?;
    let mut desk = login(&app, "operator", &password).await?;
    let item = api
        .post_json("/catalog/", json!({"name":"Journal"}))
        .await?
        .expect_status(201)
        .json()?;
    let key: Key<Product> = item["id"].as_str().unwrap().parse()?;
    let path = format!("/catalog/{key}/");
    let edit = format!("/admin/inventory/product/{key}/change/");
    api.get(&edit).await?.expect_status(403);
    desk.patch_json(&path, json!({"name":"Forbidden"}))
        .await?
        .expect_status(403);
    api.patch_json(&path, json!({"name":"Notebook"}))
        .await?
        .expect_status(200);
    desk.post_form(&edit, &[("name", "Revised"), ("listed", "false")])
        .await?
        .expect_status(303);
    api.get(&path).await?.expect_status(404);
    let stored = app.scope(Product::get(key)).await?;
    assert_eq!(stored.name, "Revised");
    assert!(!stored.listed);
    app.scope(Product::update(
        key,
        None,
        [Product::LISTED.set(true), Product::COST.set(Some(120))],
    ))
    .await?;

    // This model requires auditing on every surface. Registering an
    // independent editor must not grant storage access.
    let entry = api
        .post_json("/records/", json!({"label":"Posted"}))
        .await?
        .expect_status(201)
        .json()?;
    let entry: Key<Record> = entry["id"].as_str().unwrap().parse()?;
    assert!(matches!(
        app.scope(Record::count()).await,
        Err(Error::Forbidden)
    ));
    app.close().await;

    // Reverse registration order without a migration, recreating users,
    // changing grants, or renaming any history source.
    let reopened = endpoints(inventory().admin(staff)).project(dir.path())?;
    assert_eq!(reopened.access_plan(), plan);
    assert!(reopened.migrations().make()?.is_none());
    let app = reopened.start().await?;
    let mut api = login(&app, "seller", &password).await?;
    let mut desk = login(&app, "operator", &password).await?;
    let shown = api.get(&path).await?.expect_status(200).json()?;
    assert_eq!(shown["name"], "Revised");
    assert!(shown.get("cost").is_none());
    assert_eq!(app.scope(Product::get(key)).await?.cost, Some(120));
    api.get(&edit).await?.expect_status(403);
    desk.get(&edit).await?.expect_status(200);
    desk.delete(&path).await?.expect_status(403);
    api.delete(&path).await?.expect_status(204);
    assert_eq!(app.scope(Product::count()).await?, 0);
    assert!(
        app.audit_key::<Product>("inventory.catalog", key)
            .await?
            .is_empty()
    );
    let edits = app
        .audit_key::<Product>(Product::ADMIN_RESOURCE, key)
        .await?;
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].action, "edit");
    assert_eq!(edits[0].actor_id, operator.public_id().to_string());
    assert!(!edits[0].fields.iter().any(|field| field == "cost"));

    let remove = format!("/admin/inventory/record/{entry}/delete/");
    api.post_form(&remove, &[]).await?.expect_status(403);
    desk.post_form(&remove, &[]).await?.expect_status(303);
    api.get(&format!("/records/{entry}/"))
        .await?
        .expect_status(404);
    let posted = app.audit_key::<Record>("inventory.records", entry).await?;
    let removed = app
        .audit_key::<Record>(Record::ADMIN_RESOURCE, entry)
        .await?;
    assert_eq!((posted.len(), removed.len()), (1, 1));
    assert_eq!(posted[0].action, "create");
    assert_eq!(posted[0].actor_id, seller.public_id().to_string());
    assert_eq!(removed[0].action, "delete");
    assert_eq!(removed[0].actor_id, operator.public_id().to_string());
    app.close().await;
    Ok(())
}
