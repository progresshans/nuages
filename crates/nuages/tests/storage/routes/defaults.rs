//! Paths explicitly chosen by convention must behave like literal paths.
use super::{Item, items, start};
use nuages::prelude::*;
#[cfg(feature = "html")]
use serde_json::json;

#[test]
fn the_final_name_and_the_last_path_setting_determine_the_contract() -> Result<()> {
    let root = tempfile::tempdir()?;
    let describe = |resource: Resource<Item>| -> Result<_> {
        Ok(App::new("Catalog")
            .mount(resource)
            .project(root.path())?
            .describe())
    };
    let conventional = items("old.name")
        .api("/v1/")
        .default_api()
        .name("catalog.new-items");
    let paths = &describe(conventional)?["paths"];
    assert_eq!(
        paths["/api/new-items/"]["get"]["operationId"],
        "catalog.new-items_list"
    );
    assert!(paths.get("/v1/").is_none());
    assert!(paths.get("/api/name/").is_none());
    let explicit = items("old.name")
        .default_api()
        .api("/inventory/")
        .name("catalog.new-items");
    let custom = describe(explicit)?;
    assert_eq!(
        custom["paths"]["/inventory/"]["get"]["operationId"],
        "catalog.new-items_list"
    );
    assert!(custom["paths"].get("/api/new-items/").is_none());
    let model = Resource::<Item>::new().read_only().default_api();
    assert_eq!(
        describe(model)?["paths"]["/api/Item/"]["get"]["operationId"],
        "catalog.Item_list"
    );
    Ok(())
}

#[test]
fn path_conventions_keep_invalid_names_and_duplicate_routes_visible() -> Result<()> {
    let root = tempfile::tempdir()?;
    for name in [
        "",
        "catalog.",
        ".items",
        "catalog..items",
        "catalog.items/stock",
    ] {
        let bad = App::new("Catalog").mount(items(name).default_api());
        assert!(
            matches!(bad.project(root.path()), Err(Error::Schema(reason)) if reason.contains("invalid resource name"))
        );
    }
    let conflict = || {
        App::new("Catalog")
            .mount(items("catalog.items").default_api())
            .mount(items("archive.items").default_api())
    };
    assert!(
        matches!(conflict().project(root.path()), Err(Error::Schema(reason))
        if reason.contains("/api/items/") && reason.contains("catalog.items_list") && reason.contains("archive.items_list"))
    );
    assert!(
        conflict()
            .diagnostics(root.path())
            .iter()
            .any(|issue| issue.code() == "nuages.route.method")
    );
    // The explicit empty path never becomes an implicit opt-in.
    assert!(
        App::new("Catalog")
            .mount(items("items").default_api().api(""))
            .project(root.path())
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn an_api_mount_does_not_opt_into_html_or_staff_views() -> Result<()> {
    for site in [
        App::new("Catalog").mount(items("catalog.items").default_api()),
        App::new("Catalog")
            .accounts(Accounts::username())
            .mount(
                items("catalog.items")
                    .default_pages()
                    .default_api()
                    .default_admin(),
            )
            .api_only(),
    ] {
        let (_root, app) = start(site).await?;
        let mut guest = app.client();
        guest.get("/api/items/").await?.expect_status(200);
        guest.get("/items/").await?.expect_status(404);
        guest.get("/admin/items/").await?.expect_status(404);
        app.close().await;
    }
    Ok(())
}

#[cfg(feature = "html")]
#[tokio::test]
async fn default_surfaces_share_the_resource_and_enforce_staff_access() -> Result<()> {
    let links = Route::get(
        "links",
        "/links/",
        || json!({"type":"array"}),
        |ctx: Context| async move {
            ctx.json([
                ctx.url_for("catalog.items_detail", &[("id", "3")])?,
                ctx.url_for("catalog.page_items_list", &[])?,
                ctx.url_for("catalog.admin_items_list", &[])?,
                ctx.url_for("history.page_items_list", &[])?,
                ctx.url_for("history.admin_items_list", &[])?,
            ])
        },
    )
    .public();
    let catalog = items("old.name")
        .default_pages()
        .default_api()
        .admin(Admin::default().label("Published"))
        .name("catalog.items");
    let history = items("history.items")
        .default_pages()
        .pages("/past/")
        .default_admin()
        .admin(Admin::at("/staff/past/"));
    let (_root, app) = start(
        App::new("Catalog")
            .accounts(Accounts::username())
            .mount(catalog)
            .mount(history)
            .admin_site("/staff/")
            .route(links),
    )
    .await?;
    let mut guest = app.client();
    assert_eq!(
        guest.get("/links/").await?.expect_status(200).json()?,
        json!([
            "/api/items/3/",
            "/items/",
            "/staff/items/",
            "/past/",
            "/staff/past/"
        ])
    );
    guest.get("/items/").await?.expect_status(200);
    guest.get("/admin/items/").await?.expect_status(404);
    guest.get("/staff/items/").await?.expect_status(401);
    let user = app.test_user("supervisor").await?;
    let mut member = user.login().await?;
    member.get("/staff/items/").await?.expect_status(403);
    app.auth()?.set_staff(user.id(), true).await?;
    let mut staff = user.login().await?;
    staff.get("/staff/items/").await?.expect_status(200);
    let directory = staff.get("/staff/").await?.expect_status(200);
    assert!(directory.text()?.contains("Published"));
    app.close().await;
    Ok(())
}
