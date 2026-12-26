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
                .admin(Admin::at("/admin/books/").label("Books").group("Library"))
                .api("/api/books/"),
        )
        .mount(requests())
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
    guest.get("/admin/books/").await?.expect_status(403);
    let home = reader.get("/admin/").await?.expect_status(200);
    assert!(home.text()?.contains("Books") && !home.text()?.contains("books/add/"));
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
