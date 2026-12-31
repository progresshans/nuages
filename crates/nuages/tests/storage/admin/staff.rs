//! An ordinary back-office model needs no account, organization or owner column.
use super::*;

#[derive(Model)]
#[model(name = "library.Book", table = "library_book")]
#[schema(fields(id, title, version))]
struct Book {
    id: Key<Self>,
    title: String,
    version: Revision,
}

impl Policy for Book {
    const STAFF_PERMISSIONS: bool = true;
}

fn library() -> App {
    App::new("Library")
        .admin_site("/admin/")
        .mount(
            Resource::<Book>::new()
                .name("library.books")
                .admin(
                    Admin::at("/admin/books/")
                        .label("Books")
                        .group("Library")
                        .history_with_names(),
                )
                .api("/api/books/"),
        )
        .mount(requests())
}

#[tokio::test]
async fn a_shared_grant_has_one_control_and_separate_editor_limits() -> Result<()> {
    let app = library()
        .accounts(Accounts::username())
        .mount(
            Resource::<Book>::new()
                .name("library.archive")
                .admin(Admin::at("/archive/").label("Archive").read_only()),
        )
        .test()
        .await?;
    let manager = app.test_user("manager").await?;
    let auth = app.auth()?;
    auth.set_staff(manager.id(), true).await?;
    auth.set_permission_manager(manager.id(), true).await?;
    let editor = app
        .test_staff::<Book>("editor", &[Permission::View, Permission::Change])
        .await?;
    let mut console = manager.login().await?;
    let response = console
        .get("/admin/permissions/?user=editor")
        .await?
        .expect_status(200);
    let row = response
        .text()?
        .split("<form")
        .find(|html| html.contains(r#"name="model" value="library.Book""#))
        .unwrap();
    assert_eq!(row.matches(r#"name="change" value="1" checked"#).count(), 1);
    let live = row
        .split("<p>")
        .find(|line| line.contains("library.books"))
        .unwrap();
    let archive = row
        .split("<p>")
        .find(|line| line.contains("library.archive"))
        .unwrap();
    assert!(live.contains(r#"data-permission="change""#));
    assert!(archive.contains(r#"data-permission="view""#));
    assert!(!archive.contains(r#"data-permission="change""#));
    let home = editor
        .login()
        .await?
        .get("/admin/")
        .await?
        .expect_status(200);
    assert_eq!(
        home.text()?.matches(r#"data-permission="change""#).count(),
        1
    );
    app.close().await
}

async fn operator(app: &Application, user: &str, grants: &[Permission]) -> Result<Client> {
    let password = UuidKey::<()>::new_v4()?.to_string();
    let auth = app.auth()?;
    let actor = auth.create_user(user, &password).await?;
    auth.set_staff(actor.id, true).await?;
    if !grants.is_empty() {
        for grant in grants {
            auth.set_permission(user, &grant.for_model::<Book>(), true)
                .await?;
        }
        auth.set_membership(actor.id, user, true).await?;
    }
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":user,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

#[tokio::test]
async fn staff_fixtures_never_promote_an_existing_user_or_leave_a_partial_grant() -> Result<()> {
    use Permission::*;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let root = tempfile::tempdir()?;
    let project = library()
        .accounts(Accounts::username())
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    // A similarly named type cannot grant rights to a mounted model.
    #[derive(Model)]
    #[model(name = "library.Book", table = "shadow_book")]
    struct Shadow {
        id: Key<Self>,
    }
    impl Policy for Shadow {
        const STAFF_PERMISSIONS: bool = true;
    }
    assert!(matches!(
        app.test_staff::<Shadow>("existing", &[View]).await,
        Err(Error::Invalid(_))
    ));
    let plain = app.test_user("existing").await?;
    assert!(matches!(
        app.test_staff::<Book>("existing", &[View]).await,
        Err(Error::Duplicate)
    ));
    assert!(!auth.find_user("existing").await?.is_staff());
    plain
        .login()
        .await?
        .get("/admin/books/")
        .await?
        .expect_status(403);
    assert!(matches!(
        app.test_staff::<Book>("invalid", &[Change]).await,
        Err(Error::Validation(_))
    ));
    assert!(matches!(
        auth.find_user("invalid").await,
        Err(Error::NotFound)
    ));
    let options = SqliteConnectOptions::new().filename(project.database_path().unwrap());
    let mut db = SqliteConnection::connect_with(&options).await?;
    sqlx::raw_sql(
        "CREATE TRIGGER decline_change BEFORE INSERT ON nuages_permission
        WHEN NEW.permission='library.Book.change' BEGIN SELECT RAISE(ABORT,'stop'); END",
    )
    .execute(&mut db)
    .await?;
    let effect = "SELECT (SELECT COUNT(*) FROM nuages_account_audit), (SELECT COUNT(*) FROM nuages_permission), (SELECT COUNT(*) FROM nuages_membership)";
    let before: (i64, i64, i64) = sqlx::query_as(effect).fetch_one(&mut db).await?;
    assert!(
        app.test_staff::<Book>("new_editor", &[View, Change])
            .await
            .is_err()
    );
    assert!(matches!(
        auth.find_user("new_editor").await,
        Err(Error::NotFound)
    ));
    let after: (i64, i64, i64) = sqlx::query_as(effect).fetch_one(&mut db).await?;
    assert_eq!(before, after);
    sqlx::query("DROP TRIGGER decline_change")
        .execute(&mut db)
        .await?;
    db.close().await?;
    let editor = app
        .test_staff::<Book>("new_editor", &[View, Change])
        .await?;
    let mut browser = editor.login().await?;
    browser.get("/admin/books/").await?.expect_status(200);
    browser.get("/admin/books/add/").await?.expect_status(403);
    let current = auth.find_user("new_editor").await?;
    assert!(current.can_model::<Book>(Change));
    assert!(!current.can_model::<Book>(Add));
    let observer = app.test_staff::<Book>("observer", &[]).await?;
    let mut guest = observer.login().await?;
    guest.get("/admin/").await?.expect_status(200);
    guest.get("/admin/books/").await?.expect_status(403);
    browser.get("/admin/books/").await?.expect_status(200);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn staff_use_the_same_model_grants_on_the_menu_forms_and_api() -> Result<()> {
    use Permission::*;
    let root = tempfile::tempdir()?;
    let app = start(root.path(), library()).await?;
    let mut guest = operator(&app, "observer", &[]).await?;
    let mut reader = operator(&app, "reader", &[View]).await?;
    let mut creator = operator(&app, "creator", &[View, Add]).await?;
    let mut editor = operator(&app, "editor", &[View, Change]).await?;
    let mut remover = operator(&app, "remover", &[View, Delete]).await?;

    let home = guest.get("/admin/").await?.expect_status(200);
    assert!(!home.text()?.contains("Books"));
    assert!(!home.text()?.contains("data-permission="));
    guest.get("/admin/books/").await?.expect_status(403);
    let home = reader.get("/admin/").await?.expect_status(200);
    assert!(home.text()?.contains("Books") && !home.text()?.contains("books/add/"));
    assert_eq!(home.text()?.matches("data-permission=").count(), 1);
    assert!(home.text()?.contains(r#"data-permission="view""#));
    for (client, grant) in [
        (&mut creator, Add),
        (&mut editor, Change),
        (&mut remover, Delete),
    ] {
        let home = client.get("/admin/?lang=en").await?.expect_status(200);
        let html = home.text()?;
        assert!(html.contains("My model permissions"));
        assert!(html.contains(&format!("data-permission=\"{}\"", grant.name())));
        assert_eq!(html.matches("data-permission=").count(), 2);
    }
    let create = "/admin/books/add/";
    reader
        .post_form(create, &[("title", "Unauthorized")])
        .await?
        .expect_status(403);
    creator
        .post_form(create, &[("title", "First")])
        .await?
        .expect_status(303);
    let item = "/api/books/1/";
    let detail = "/admin/books/1/";
    let delete = "/admin/books/1/delete/";
    assert_eq!(guest.get("/api/books/").await?.json()?["items"], json!([]));
    let read = reader.get(detail).await?.expect_status(200);
    assert!(read.text()?.contains("First"));
    assert!(!read.text()?.contains("change/") && !read.text()?.contains("delete/"));
    creator
        .patch_json(item, json!({"title":"No","version":1}))
        .await?
        .expect_status(403);
    editor
        .patch_json(item, json!({"title":"Second","version":1}))
        .await?
        .expect_status(200);
    editor
        .post_form(delete, &[("version", "2")])
        .await?
        .expect_status(403);
    remover
        .get("/admin/books/1/change/")
        .await?
        .expect_status(403);
    let html = remover.get(detail).await?.expect_status(200);
    assert!(html.text()?.replace("&#x2f;", "/").contains(delete));
    let history = reader
        .get("/admin/books/1/history/")
        .await?
        .expect_status(200);
    assert!(history.text()?.contains("title"));
    assert!(history.text()?.contains("creator") && history.text()?.contains("editor"));
    assert!(!history.text()?.contains("Second"));
    remover
        .post_form(delete, &[("version", "1")])
        .await?
        .expect_status(409);
    remover
        .post_form(delete, &[("version", "2")])
        .await?
        .expect_status(303);
    reader.get(item).await?.expect_status(404);

    // Only the signed-in operator's committed actions, including deletion.
    // The row no longer exists, so the home does not attempt a detail lookup.
    for (client, action) in [
        (&mut creator, "create"),
        (&mut editor, "edit"),
        (&mut remover, "delete"),
    ] {
        let home = client.get("/admin/").await?.expect_status(200);
        let html = home.text()?;
        assert_eq!(html.matches("data-action=").count(), 1);
        assert!(html.contains(&format!("data-action=\"{action}\"")));
        assert!(html.contains("<time datetime="));
        assert!(!html.contains("First") && !html.contains("Second"));
    }
    let read = reader.get("/admin/").await?.expect_status(200);
    assert!(!read.text()?.contains("data-action="));
    let events = app.audit("library.books", 1).await?;
    assert_eq!(
        events.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
        ["create", "edit", "delete"]
    );
    assert_eq!(events[1].fields, ["title"]);
    assert_ne!(events[0].actor_id, events[1].actor_id);
    assert_eq!(events[2].version, Some(2));
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn a_personal_summary_tracks_the_current_view_grant_and_limits_only_the_display() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let app = start(root.path(), library().audit_scopes()).await?;
    let auth = app.auth()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let actor = auth.create_user("cataloguer", &password).await?;
    let view = Permission::View.for_model::<Book>();
    auth.provision_staff(actor.id, "cataloguers", &view).await?;
    for permission in [Permission::Add, Permission::Delete] {
        auth.set_permission("cataloguers", &permission.for_model::<Book>(), true)
            .await?;
    }
    let mut client = app.client();
    let login = json!({"username":"cataloguer","password":password});
    client
        .post_json("/api/auth/login/", login.clone())
        .await?
        .expect_status(200);
    for _ in 0..10 {
        client
            .post_form("/admin/books/add/", &[("title", "Private draft")])
            .await?
            .expect_status(303);
    }
    client
        .post_form("/admin/books/1/delete/", &[("version", "1")])
        .await?
        .expect_status(303);
    let home = client.get("/admin/?lang=en").await?.expect_status(200);
    let html = home.text()?;
    assert!(html.contains("My recent actions") && !html.contains("Private draft"));
    let mut events = html.split("data-action=\"").skip(1);
    assert!(events.next().unwrap().starts_with("delete\""));
    assert_eq!(events.filter(|e| e.starts_with("create\"")).count(), 9);
    assert_eq!(app.audit("library.books", 1).await?.len(), 2);

    auth.set_permission("cataloguers", &view, false).await?;
    let mut client = app.client();
    client
        .post_json("/api/auth/login/", login)
        .await?
        .expect_status(200);
    let home = client.get("/admin/").await?.expect_status(200);
    assert!(!home.text()?.contains("Books") && !home.text()?.contains("data-action="));
    app.close().await;
    Ok(())
}
