//! End-to-end staff editor with the ordinary storage model and no Policy.
mod children;
mod operations;
mod references;
use super::start;
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Title", table = "standalone_title", ordering = [text.asc()])]
struct Title {
    id: Key<Self>,
    #[column(max_len = 32)]
    text: String,
    #[column(private)]
    editor_secret: Option<String>,
    #[column(auto_now_add)]
    first_saved: UtcDateTime,
    #[column(auto_now)]
    last_saved: UtcDateTime,
}

fn admin(site: &mut AdminSite) {
    site.register::<Title>();
}

#[tokio::test]
async fn one_line_installs_staff_crud_and_history_without_changing_direct_access() -> Result<()> {
    use Permission::*;
    let dir = tempfile::tempdir()?;
    let app = start(
        dir.path(),
        App::new("Library").admin_site("/admin/").admin(admin),
    )
    .await?;
    let reader = app.test_staff::<Title>("reader", &[View]).await?;
    let operator = app
        .test_staff::<Title>("operator", &[View, Add, Change, Delete])
        .await?;
    let mut reader = reader.login().await?;
    let mut editor = operator.login().await?;
    let add = "/admin/library/title/add/";
    let detail = "/admin/library/title/1/";
    let edit = "/admin/library/title/1/change/";
    let delete = "/admin/library/title/1/delete/";
    let history = "/admin/library/title/1/history/";
    // No public endpoints or automatically inferred public schema.
    assert!(
        Title::FIELDS
            .iter()
            .all(|f| !f.readable && !f.create && !f.update)
    );
    app.client().get("/api/Title/").await?.expect_status(404);
    reader
        .get("/admin/library/title/")
        .await?
        .expect_status(200);
    reader.get(add).await?.expect_status(403);
    reader
        .post_form(add, &[("text", "forged")])
        .await?
        .expect_status(403);
    let form = editor.get(add).await?.expect_status(200);
    assert!(form.text()?.contains("name=\"text\""));
    assert!(!form.text()?.contains("editor_secret"));
    assert!(!form.text()?.contains("name=\"first_saved\""));
    assert!(!form.text()?.contains("name=\"last_saved\""));
    editor
        .post_form(
            add,
            &[
                ("first_saved", "2000-01-01T00:00:00Z"),
                ("text", "injected"),
            ],
        )
        .await?
        .expect_status(403);
    editor
        .post_form(add, &[("editor_secret", "hidden"), ("text", "injected")])
        .await?
        .expect_status(403);
    editor
        .post_form(add, &[("text", "Original")])
        .await?
        .expect_status(303);
    let key = Key::<Title>::new(1)?;
    let stored = app.scope(Title::get(key)).await?;
    assert_eq!(stored.text, "Original");
    assert_eq!(stored.first_saved, stored.last_saved);
    assert!(stored.editor_secret.is_none());
    app.scope(Title::update(
        key,
        None,
        [Title::EDITOR_SECRET.set(Some("admin must not see this".into()))],
    ))
    .await?;
    let page = reader.get(detail).await?.expect_status(200);
    assert!(page.text()?.contains("Original"));
    assert!(!page.text()?.contains("admin must not see this"));
    reader
        .post_form(edit, &[("text", "unavailable")])
        .await?
        .expect_status(403);
    editor
        .post_form(edit, &[("text", "Changed")])
        .await?
        .expect_status(303);
    let changed = app.scope(Title::get(key)).await?;
    assert_eq!(changed.text, "Changed");
    assert_eq!(changed.first_saved, stored.first_saved);
    assert!(changed.last_saved >= stored.first_saved);
    assert_eq!(
        changed.editor_secret.as_deref(),
        Some("admin must not see this")
    );
    let entries = reader.get(history).await?.expect_status(200);
    assert!(entries.text()?.contains("text"));
    assert!(!entries.text()?.contains("editor_secret"));
    reader.post_form(delete, &[]).await?.expect_status(403);
    editor.post_form(delete, &[]).await?.expect_status(303);
    assert_eq!(app.scope(Title::count()).await?, 0);
    for name in ["Alpha", "Beta"] {
        app.scope(Title::create([Title::TEXT.set(name.to_owned())]))
            .await?;
    }
    let sorted = reader
        .get("/admin/library/title/")
        .await?
        .expect_status(200);
    let html = sorted.text()?;
    assert!(html.find("Alpha").unwrap() < html.find("Beta").unwrap());
    let log = app.audit_key::<Title>(Title::ADMIN_RESOURCE, key).await?;
    assert_eq!(
        log.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
        ["create", "edit", "delete"]
    );
    assert_eq!(log[1].fields, ["text"]);
    assert!(
        log.iter()
            .all(|e| e.actor_id == operator.public_id().to_string())
    );
    app.close().await;
    Ok(())
}

#[derive(Model)]
#[model(name = "shop.Goods", table = "standalone_goods", ordering = [label])]
#[schema(fields(id, label, version))]
struct Goods {
    id: UuidKey<Self>,
    label: String,
    #[column(default = false)]
    published: bool,
    version: Revision,
}

impl Policy for Goods {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Self::PUBLISHED.eq(true)
    }
}

fn public() -> Resource<Goods> {
    Resource::new()
        .name("shop.goods")
        .read_only()
        .api("/goods/")
}

fn goods(site: &mut AdminSite) {
    site.register::<Goods>()
        .at("/staff/goods/")
        .list(|g| (g.id, g.label))
        .order_by(|g| g.label.asc())
        .search(|g| g.label)
        .sortable(|g| g.label)
        .page_size(5)
        .label("Products");
}

#[tokio::test]
async fn public_policy_stays_separate_from_staff_and_preserves_uuid_and_version() -> Result<()> {
    use Permission::*;
    let dir = tempfile::tempdir()?;
    let app = start(
        dir.path(),
        App::new("Store")
            .admin(goods)
            .resource(public())
            .admin_site("/staff/"),
    )
    .await?;
    let auth = app.auth()?;
    let user = app.test_user("operator").await?;
    auth.set_staff(user.id(), true).await?;
    auth.set_model_permissions::<Goods>(user.id(), &[View, Add, Change])
        .await?;
    let mut editor = user.login().await?;
    editor
        .post_form("/staff/goods/add/", &[("label", "Visible only to staff")])
        .await?
        .expect_status(303);
    let row = app.scope(Goods::one()).await?;
    assert!(!row.published);
    let path = format!("/goods/{}/", row.id);
    app.client().get(&path).await?.expect_status(404);
    editor.get(&path).await?.expect_status(404);
    let page = editor
        .get("/staff/goods/?q=Visible&sort=label")
        .await?
        .expect_status(200);
    assert!(page.text()?.contains("Visible only to staff"));
    let edit = format!("/staff/goods/{}/change/", row.id);
    editor
        .post_form(&edit, &[("label", "New"), ("version", "1")])
        .await?
        .expect_status(303);
    editor
        .post_form(&edit, &[("label", "Stale"), ("version", "1")])
        .await?
        .expect_status(409);
    assert_eq!(app.scope(Goods::get(row.id)).await?.label, "New");
    editor
        .post_form("/staff/goods/add/", &[("label", "Zebra")])
        .await?
        .expect_status(303);
    let sorted = editor.get("/staff/goods/").await?.expect_status(200);
    let html = sorted.text()?;
    assert!(html.find("New").unwrap() < html.find("Zebra").unwrap());
    assert_eq!(app.scope(Goods::first()).await?.unwrap().label, "Zebra");
    assert_eq!(
        app.audit_key::<Goods>(Goods::ADMIN_RESOURCE, row.id)
            .await?
            .len(),
        2
    );
    assert!(
        app.audit_key::<Goods>("shop.goods", row.id)
            .await?
            .is_empty()
    );
    app.close().await;
    Ok(())
}

#[test]
fn an_independent_editor_cannot_bypass_a_protected_mount_or_expose_a_private_column() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let app = || App::new("Shop").accounts(Accounts::username());
    for declaration in [
        app().mount(public()).admin(goods),
        app().admin(goods).mount(public()),
        app().admin(goods).admin(goods),
        app().admin(|site| {
            site.register::<Goods>()
                .list(|g| g.id)
                .order_by(|g| g.label);
        }),
        app().admin(|site| {
            site.register::<Title>().list(|t| t.text).sortable(|t| t.id);
        }),
        app().admin(|site| {
            site.register::<Title>().list(|t| t.editor_secret);
        }),
        app().admin(|site| {
            site.register::<Title>()
                .field(Title::EDITOR_SECRET, FieldOptions::new().trim());
        }),
        app().admin(|site| {
            site.register::<Title>()
                .field(Title::TEXT, FieldOptions::new().max_len(33));
        }),
        app().admin(|site| {
            site.register::<Title>()
                .field(Title::TEXT, FieldOptions::new().trim())
                .field(Title::TEXT, FieldOptions::new().label("Title"));
        }),
    ] {
        assert!(matches!(
            declaration.project(root.path()),
            Err(Error::Schema(_))
        ));
    }
    Ok(())
}
