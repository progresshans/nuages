//! The category name is projected into the catalog with a single prefetched
//! batch, after the page has been chosen using the same typed path.
use nuages::{data::measure_queries, prelude::*};

#[derive(Model)]
#[model(name = "desk.Category", table = "editor_category")]
struct Category {
    id: Key<Self>,
    name: Option<String>,
    #[column(private)]
    confidential: Option<String>,
}

#[derive(Model)]
#[model(name = "desk.Product", table = "editor_product")]
struct Product {
    id: Key<Self>,
    title: String,
    #[column(on_delete=SetNull, label="Category")]
    category: Option<Ref<Category>>,
    #[column(private, on_delete=SetNull)]
    secret: Option<Ref<Category>>,
}

fn products(site: &mut AdminSite) {
    site.register::<Product>()
        .at("/desk/")
        .list(|p| (p.id, p.title))
        .search(|p| p.title)
        .related(|p| p.category.name);
}

#[tokio::test]
async fn related_text_honors_grants_and_never_fetches_per_product() -> Result<()> {
    let app = App::new("Store")
        .accounts(Accounts::username())
        .admin_site("/admin/")
        .admin(products)
        .admin(|site| {
            site.register::<Category>().list(|c| c.name);
        })
        .test()
        .await?;
    let zulu = app
        .scope(Category::create([
            Category::NAME.set(Some("Zulu".into())),
            Category::CONFIDENTIAL.set(Some("staff secret".into())),
        ]))
        .await?;
    let amber = app
        .scope(Category::create([Category::NAME.set(Some("Amber".into()))]))
        .await?;
    for (name, id) in [
        ("Journal", Some(zulu.id)),
        ("Pens", Some(amber.id)),
        ("Tape", Some(amber.id)),
        ("Unassigned", None),
    ] {
        app.scope(Product::create([
            Product::TITLE.set(name.into()),
            Product::CATEGORY.set(id.map(Ref::new)),
        ]))
        .await?;
    }
    let account = app
        .test_staff::<Product>("operator", &[Permission::View])
        .await?;
    let mut denied = account.login().await?;
    for path in [
        "/desk/",
        "/desk/1/",
        "/desk/?q=Zulu",
        "/desk/?category=Amber",
        "/desk/?category:blank=null",
        "/desk/?category:blank=empty",
        "/desk/?sort=category",
    ] {
        denied.get(path).await?.expect_status(403);
    }
    assert!(!denied.get("/admin/").await?.text()?.contains("Product"));
    app.auth()?
        .set_model_permissions::<Category>(account.id(), &[Permission::View])
        .await?;
    let mut staff = account.login().await?;
    let (one, small) = measure_queries(staff.get("/desk/?category=Zulu")).await;
    let filtered = one?.expect_status(200);
    assert!(filtered.text()?.contains("Journal"));
    assert!(!filtered.text()?.contains("Unassigned"));
    let (all, large) = measure_queries(staff.get("/desk/?sort=category")).await;
    let all = all?.expect_status(200);
    let html = all.text()?;
    let position = |name: &str| html.find(name).unwrap();
    assert!(position("Pens") < position("Journal") && position("Tape") < position("Journal"));
    assert!(position("Journal") < position("Unassigned"));
    assert!(html.contains("Amber") && html.contains("Zulu"));
    assert!(!html.contains("staff secret"));
    assert!(html.contains("sort=-category") && html.contains("name=\"category\""));
    assert_eq!(large.statements, small.statements);
    // Three more parents, only one more distinct non-null target.
    assert_eq!(large.rows_returned, small.rows_returned + 4);
    let detail = staff.get("/desk/1/").await?.expect_status(200);
    assert!(detail.text()?.contains("Zulu") && !detail.text()?.contains("staff secret"));
    let found = staff.get("/desk/?q=mbe").await?.expect_status(200);
    let html = found.text()?;
    assert!(html.contains("Pens") && html.contains("Tape"));
    assert!(!html.contains("Journal"));
    let local = staff.get("/desk/?q=Unassigned").await?.expect_status(200);
    assert!(local.text()?.contains("Unassigned"));
    assert!(!local.text()?.contains("Journal"));
    let wrong = staff.get("/desk/?category=mbe").await?.expect_status(200);
    assert!(!wrong.text()?.contains("Pens"));
    for (name, label) in [("Binder", None), ("Bookends", Some(String::new()))] {
        let category = app
            .scope(Category::create([Category::NAME.set(label)]))
            .await?;
        app.scope(Product::create([
            Product::TITLE.set(name.into()),
            Product::CATEGORY.set(Some(Ref::new(category.id))),
        ]))
        .await?;
    }
    // Use the same ORM path against a missing target, a present target with
    // NULL text, and one with an empty string. Never coalesce the last two.
    let missing = Product::filter(|p| p.category.name.is_null());
    assert_eq!(app.scope(missing.clone().count()).await?, 2);
    assert_eq!(
        app.scope(missing.filter(|p| p.category.is_not_null()).one())
            .await?
            .title,
        "Binder"
    );
    let empty = Product::filter(|p| p.category.name.eq(Some(String::new())));
    assert_eq!(app.scope(empty.one()).await?.title, "Bookends");
    let missing = staff
        .get("/desk/?category:blank=null")
        .await?
        .expect_status(200);
    let html = missing.text()?;
    assert!(html.contains("Binder") && html.contains("Unassigned"));
    assert!(html.contains("name=\"category:blank\"") && !html.contains("Bookends"));
    let empty = staff
        .get("/desk/?category:blank=empty")
        .await?
        .expect_status(200);
    let html = empty.text()?;
    assert!(html.contains("Bookends") && !html.contains("Binder") && !html.contains("Unassigned"));
    for path in [
        "/desk/?category=Amber&category:blank=empty",
        "/desk/?category:blank=unknown",
    ] {
        staff.get(path).await?.expect_status(400);
    }
    staff
        .get("/desk/?sort=confidential")
        .await?
        .expect_status(400);
    app.auth()?
        .set_model_permissions::<Category>(account.id(), &[])
        .await?;
    account
        .login()
        .await?
        .get("/desk/?sort=-category")
        .await?
        .expect_status(403);
    app.close().await
}

#[tokio::test]
async fn grant_preview_preserves_stored_rights_and_respects_editor_limits() -> Result<()> {
    use Permission::*;
    use serde_json::json;
    let app = App::new("Store")
        .accounts(Accounts::username())
        .admin_site("/admin/")
        .admin(|site| {
            site.register::<Product>()
                .list(|p| p.title)
                .order_by(|p| p.id.asc())
                .related(|p| p.category.name)
                .read_only()
                .page("titles", "Titles", |_, page| {
                    Response::json_attachment("titles.json", page)
                });
            site.register::<Category>();
        })
        .test()
        .await?;
    for title in ["Zulu", "Amber"] {
        app.scope(Product::create([Product::TITLE.set(title.into())]))
            .await?;
    }
    let clerk = app.test_staff::<Product>("clerk", &[View, Change]).await?;
    let manager = app.test_user("manager").await?;
    let auth = app.auth()?;
    auth.set_staff(manager.id(), true).await?;
    auth.set_permission_manager(manager.id(), true).await?;
    let mut console = manager.login().await?;
    let url = "/admin/permissions/?user=clerk";
    let export = "/admin/desk/product/pages/titles/";
    fn product_rights(html: &str) -> &str {
        html.split("<form")
            .find(|form| form.contains(r#"name="model" value="desk.Product""#))
            .unwrap()
    }

    let before = console.get(url).await?.expect_status(200);
    let row = product_rights(before.text()?);
    assert!(row.contains("읽기 전용") && row.contains("desk.Category.view"));
    assert!(row.contains(r#"name="change" value="1" checked"#));
    assert!(!row.contains("data-permission="));
    clerk.login().await?.get(export).await?.expect_status(403);
    auth.provision_staff(clerk.id(), "catalog", "desk.Category.view")
        .await?;
    let after = console.get(url).await?.expect_status(200);
    let row = product_rights(after.text()?);
    assert!(after.text()?.contains("그룹에서 허용"));
    assert!(!row.contains("desk.Category.view"));
    assert!(row.contains(r#"data-permission="view""#));
    assert!(!row.contains(r#"data-permission="change""#));
    // Keep the existing direct change grant even when this desk is read-only.
    assert!(row.contains(r#"name="change" value="1" checked"#));
    console
        .post_form(
            "/admin/permissions/",
            &[
                ("user", "clerk"),
                ("model", "desk.Product"),
                ("previous", "view,change"),
                ("view", "1"),
                ("change", "1"),
            ],
        )
        .await?
        .expect_status(303);
    assert!(auth.find_user("clerk").await?.can_model::<Product>(Change));

    // The registration may use the key already present in staff links for
    // ordering. It does not expose that key in a download or user sort menu.
    let mut viewer = clerk.login().await?;
    let rows = viewer.get(export).await?.expect_status(200).json()?;
    assert_eq!(rows["items"], json!([{"title":"Zulu"}, {"title":"Amber"}]));
    viewer
        .get("/admin/desk/product/?sort=id")
        .await?
        .expect_status(400);
    viewer
        .get("/admin/desk/product/1/change/")
        .await?
        .expect_status(404);
    console.get(export).await?.expect_status(403);
    app.close().await
}

#[test]
fn a_related_column_requires_a_visible_reference_and_target_editor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let build = || App::new("Store").accounts(Accounts::username());
    let registered = || {
        build().admin(|site| {
            site.register::<Category>();
        })
    };
    for app in [
        build().admin(products),
        build().admin(|admin| {
            admin
                .register::<Product>()
                .autocomplete(|p| p.category.name);
        }),
        registered().admin(|admin| {
            admin.register::<Product>().autocomplete(|p| p.secret.name);
        }),
        registered().admin(|admin| {
            admin
                .register::<Product>()
                .autocomplete(|p| p.category.confidential);
        }),
        build().admin(products).admin(|site| {
            site.register::<Category>().list(|c| c.id);
        }),
        registered().admin(|site| {
            site.register::<Product>()
                .related(|p| p.category.confidential);
        }),
        registered().admin(|site| {
            site.register::<Product>().related(|p| p.secret.name);
        }),
        registered().admin(|site| {
            site.register::<Product>()
                .field(Product::CATEGORY, FieldOptions::new().alias("raw_key"))
                .related(|p| p.category.name);
        }),
        registered().admin(|site| {
            site.register::<Product>()
                .related(|p| p.category.name)
                .related(|p| p.category.name);
        }),
    ] {
        assert!(matches!(app.project(dir.path()), Err(Error::Schema(_))));
    }
    Ok(())
}
