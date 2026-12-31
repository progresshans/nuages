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
