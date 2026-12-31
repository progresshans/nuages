use nuages::prelude::*;

#[derive(Model)]
#[model(name = "catalog.Item", table = "editor_item")]
struct Item {
    id: Key<Self>,
    title: String,
    #[column(min = 0)]
    stock: i64,
    #[column(private)]
    cost: Option<i64>,
    version: Revision,
}

#[tokio::test]
async fn selected_changes_and_history_roll_back_together_after_a_late_failure() -> Result<()> {
    use Permission::*;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let app = App::new("Store")
        .accounts(Accounts::username())
        .admin(|site| {
            site.register::<Item>()
                .list(|i| (i.title, i.stock))
                .list_edit(|i| i.stock);
        })
        .test()
        .await?;
    for (title, stock) in [("First", 1), ("Second", 2)] {
        app.scope(Item::create([
            Item::TITLE.set(title.into()),
            Item::STOCK.set(stock),
        ]))
        .await?;
    }
    let mut reader = app.staff::<Item>("viewer", &[View]).await?;
    let mut editor = app.staff::<Item>("operator", &[View, Change]).await?;
    let edit = "/admin/catalog/item/edit-list/";
    reader.get(edit).await?.expect_status(403);
    let page = editor.get(edit).await?.expect_status(200);
    let html = page.text()?;
    assert!(html.contains("row:1:stock") && html.contains("row:2:stock"));
    assert!(!html.contains("row:1:cost") && !html.contains("row:1:title"));
    let data = [
        ("selected", "1:1"),
        ("row:1:stock", "3"),
        ("selected", "2:1"),
        ("row:2:stock", "4"),
    ];
    reader.post_form(edit, &data).await?.expect_status(403);
    editor
        .post_form(edit, &[("selected", "1:1"), ("row:1:cost", "9")])
        .await?
        .expect_status(403);
    let db = SqliteConnectOptions::new().filename(app.database_path());
    let mut conn = SqliteConnection::connect_with(&db).await?;
    sqlx::query(
        "CREATE TRIGGER reject_second_edit BEFORE INSERT ON nuages_audit
       WHEN NEW.resource = 'admin.catalog.Item' AND NEW.object_id = 2
       BEGIN SELECT RAISE(ABORT,'cannot record change'); END",
    )
    .execute(&mut conn)
    .await?;
    editor.post_form(edit, &data).await?.expect_status(500);
    sqlx::query("DROP TRIGGER reject_second_edit")
        .execute(&mut conn)
        .await?;
    conn.close().await?;
    let stock_rows = Item::order_by(|i| i.id.asc()).values(|i| i.stock);
    let stocks = || app.scope(stock_rows.all());
    assert_eq!(stocks().await?, [1, 2]);
    for id in [1, 2] {
        assert!(app.audit(Item::ADMIN_RESOURCE, id).await?.is_empty());
    }
    // The original versions still work. Replaying either one after the
    // successful retry must leave both rows and audit entries unchanged.
    editor.post_form(edit, &data).await?.expect_status(303);
    editor.post_form(edit, &data).await?.expect_status(409);
    assert_eq!(stocks().await?, [3, 4]);
    for id in [1, 2] {
        let entries = app.audit(Item::ADMIN_RESOURCE, id).await?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].fields, ["stock"]);
        assert_eq!(entries[0].version, Some(2));
    }
    app.close().await
}

#[derive(Model)]
#[model(name = "catalog.Page", table = "editor_page")]
struct Page {
    id: Key<Self>,
    label: String,
}

#[derive(Model)]
#[model(name = "catalog.Link", table = "editor_link")]
struct Link {
    id: Key<Self>,
    #[column(on_delete=Cascade)]
    owner: Ref<Page>,
    #[column(on_delete=SetNull)]
    destination: Option<Ref<Page>>,
    label: String,
    #[column(private)]
    secret: String,
}

#[tokio::test]
async fn standalone_editors_keep_foreign_key_actions_and_hide_unavailable_inputs() -> Result<()> {
    let app = App::new("Catalog")
        .accounts(Accounts::username())
        .admin(|site| {
            site.register::<Page>();
            site.register::<Link>()
                .field(Link::LABEL, FieldOptions::new().trim());
        })
        .test()
        .await?;
    let owner = app
        .scope(Page::create([Page::LABEL.set("owner".into())]))
        .await?;
    let dest = app
        .scope(Page::create([Page::LABEL.set("destination".into())]))
        .await?;
    let link = app
        .scope(Link::create([
            Link::OWNER.set(Ref::new(owner.id)),
            Link::DESTINATION.set(Some(Ref::new(dest.id))),
            Link::LABEL.set("  More  ".into()),
            Link::SECRET.set("sensitive".into()),
        ]))
        .await?;
    let mut editor = app.staff::<Link>("editor", &Permission::ALL).await?;
    // Neither a hidden required field nor an unselected relationship can
    // safely be provided by an automatically generated creation form.
    editor
        .get("/admin/catalog/link/add/")
        .await?
        .expect_status(403);
    editor
        .post_form("/admin/catalog/link/add/", &[("label", "forged")])
        .await?
        .expect_status(403);
    let path = format!("/admin/catalog/link/{}/change/", link.id);
    let response = editor.get(&path).await?.expect_status(200);
    assert!(response.text()?.contains("  More  "));
    assert_eq!(app.scope(Link::get(link.id)).await?.label, "  More  ");
    assert!(!response.text()?.contains("sensitive"));
    assert!(!response.text()?.contains("name=\"owner_id\""));
    editor
        .post_form(&path, &[("label", "Changed"), ("secret", "leaked")])
        .await?
        .expect_status(403);
    editor
        .post_form(&path, &[("label", "  Changed  ")])
        .await?
        .expect_status(303);
    app.scope(Page::delete(dest.id, None)).await?;
    let updated = app.scope(Link::get(link.id)).await?;
    assert_eq!(updated.owner.id(), owner.id);
    assert!(updated.destination.is_none());
    assert_eq!(updated.secret, "sensitive");
    assert_eq!(updated.label, "Changed");
    app.scope(Page::delete(owner.id, None)).await?;
    assert_eq!(app.scope(Link::count()).await?, 0);
    assert_eq!(
        app.audit_key::<Link>(Link::ADMIN_RESOURCE, link.id)
            .await?
            .len(),
        1
    );
    app.close().await
}

#[test]
fn a_parent_editor_never_weakens_a_protected_childs_delete_guard() -> Result<()> {
    #[derive(Model)]
    #[model(name = "catalog.Locked", table = "editor_locked")]
    #[schema(fields(id, title))]
    struct Locked {
        id: Key<Self>,
        title: String,
        #[column(on_delete=Cascade)]
        page: Ref<Page>,
    }
    impl Policy for Locked {}
    let root = tempfile::tempdir()?;
    let app = || {
        App::new("Protected")
            .accounts(Accounts::username())
            .admin(|site| {
                site.register::<Page>();
            })
            .mount(Resource::<Locked>::new().read_only().default_api())
    };
    let issues = app().diagnostics(root.path());
    assert!(
        issues
            .iter()
            .any(|issue| issue.is_error() && issue.code() == "nuages.model.restrict_delete")
    );
    assert!(matches!(app().project(root.path()), Err(Error::Schema(_))));
    Ok(())
}
