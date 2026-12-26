//! Add one consumer feature to an existing database and exercise both readers.
#[path = "../../examples/discussion/comments.rs"]
mod comments;

use nuages::{Application, Client, Result, UuidKey};
use serde_json::json;

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut c = app.client();
    c.post_json(
        "/api/auth/login/",
        json!({"username":name, "password":password}),
    )
    .await?
    .expect_status(200);
    Ok(c)
}

async fn add_thread(writer: &mut Client, editor: &mut Client) -> Result<()> {
    let post = "/api/articles/1/";
    assert_eq!(
        writer.get(post).await?.expect_status(200).json()?["title"],
        "First story"
    );
    // Both the author and editor can read this draft, neither may link it.
    for client in [&mut *writer, &mut *editor] {
        client
            .post_json("/api/comments/", json!({"post_id":"1","body":"Too soon"}))
            .await?
            .expect_status(422);
    }
    assert!(
        !writer
            .get("/articles/1/")
            .await?
            .expect_status(200)
            .text()?
            .contains("name=\"post_id\"")
    );
    editor
        .patch_json(post, json!({"version":1,"review_note":"staff only"}))
        .await?
        .expect_status(200);
    editor
        .post_json("/api/articles/1/publish/", json!({"version":2}))
        .await?
        .expect_status(200);
    let page = writer.get("/articles/1/").await?.expect_status(200);
    assert!(page.text()?.contains("name=\"post_id\""));
    let created = writer
        .post_form(
            "/comments/new/",
            &[("post_id", "1"), ("body", "  Hello <reader>  ")],
        )
        .await?
        .expect_status(303);
    assert_eq!(created.header("location"), Some("/comments/1/"));
    let visible = editor
        .get("/api/comments/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(visible["post"], json!({"id":"1","title":"First story"}));
    assert_eq!(visible["author"]["username"], "writer");
    assert_eq!(visible["body"], "Hello <reader>");
    editor
        .patch_json("/api/comments/1/", json!({"version":1,"body":"substitute"}))
        .await?
        .expect_status(403);
    writer
        .patch_json(
            "/api/comments/1/",
            json!({"version":1,"body":"Edited <reply>"}),
        )
        .await?
        .expect_status(200);
    Ok(())
}

async fn moderate(app: &Application, writer: &mut Client, editor: &mut Client) -> Result<()> {
    let mut guest = app.client();
    let thread = "/api/articles/1/comments/";
    assert_eq!(
        guest
            .get("/api/articles/987/comments/")
            .await?
            .expect_status(200)
            .json()?,
        json!({"items": [], "page": 1, "has_next": false})
    );
    let html = guest.get("/articles/1/comments/").await?.expect_status(200);
    assert!(html.text()?.contains("Edited &lt;reply&gt;"));
    let later = guest
        .get("/articles/1/comments/?page=2")
        .await?
        .expect_status(200);
    let links = later.text()?.replace("&#x2f;", "/");
    assert!(links.contains(r#"href="/articles/1/comments/?page=1""#));
    assert!(links.contains(r#"href="/api/articles/1/comments/?page=2""#));
    assert!(!links.contains("page=3"));
    assert_eq!(
        guest.get(thread).await?.expect_status(200).json()?["items"][0]["body"],
        "Edited <reply>"
    );
    writer
        .post_json("/api/comments/1/hide/", json!({"version":2}))
        .await?
        .expect_status(403);
    editor
        .post_form("/admin/comments/1/hide/", &[("version", "2")])
        .await?
        .expect_status(303);
    for path in [thread, "/api/comments/?q=Edited"] {
        assert_eq!(
            guest.get(path).await?.expect_status(200).json()?["items"],
            json!([])
        );
    }
    writer.get("/api/comments/1/").await?.expect_status(404);
    let hidden = editor
        .get("/admin/comments/?hidden=true&q=Edited")
        .await?
        .expect_status(200);
    assert!(hidden.text()?.contains("Edited &lt;reply&gt;"));
    editor
        .post_json("/api/comments/1/restore/", json!({"version":3}))
        .await?
        .expect_status(200);
    let reply = guest
        .get("/api/comments/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(reply["hidden"], false);
    assert_eq!(
        app.audit("board.comments", 1).await?.last().unwrap().action,
        "board.restore_comment"
    );
    Ok(())
}

#[tokio::test]
async fn extend_an_existing_board_with_moderated_comments() -> Result<()> {
    let root = tempfile::tempdir()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let base = board_app::app().project(root.path())?;
    base.migrations().make()?;
    base.migration_command("apply").await?;
    let original = base.start().await?;
    original.auth()?.create_user("writer", &password).await?;
    let editor = original.auth()?.create_user("editor", &password).await?;
    original
        .auth()?
        .provision_staff(editor.id, "editors", "board.publish")
        .await?;
    login(&original, "writer", &password)
        .await?
        .post_json(
            "/api/articles/",
            json!({"title":"First story","content":"Welcome"}),
        )
        .await?
        .expect_status(201);
    original.close().await;

    // The optional French pack extends the language enum of existing paths.
    let extended = comments::app().project(root.path())?;
    let after = extended.describe();
    for (path, operation) in base.describe()["paths"].as_object().unwrap() {
        let current = &after["paths"][path];
        #[cfg(not(feature = "french"))]
        assert_eq!(current, operation, "{path}");
        #[cfg(feature = "french")]
        {
            let mut expected = operation.clone();
            for method in expected.as_object_mut().unwrap().values_mut() {
                for param in method["parameters"].as_array_mut().into_iter().flatten() {
                    if param["name"] == "lang" {
                        param["schema"]["enum"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!("fr"));
                    }
                }
            }
            assert_eq!(current, &expected, "{path}");
        }
    }
    extended.migrations().make()?;
    extended.migration_command("apply").await?;
    let app = extended.start().await?;
    let mut writer = login(&app, "writer", &password).await?;
    let mut editor = login(&app, "editor", &password).await?;
    add_thread(&mut writer, &mut editor).await?;
    moderate(&app, &mut writer, &mut editor).await?;
    // Editorial permissions do not implicitly grant access to a new module.
    editor.get("/admin/notices/").await?.expect_status(403);
    let id = app.auth()?.find_user("editor").await?.id;
    app.auth()?
        .set_model_permissions::<desk_kit::Notice>(
            id,
            &[nuages::Permission::View, nuages::Permission::Add],
        )
        .await?;
    let mut editor = login(&app, "editor", &password).await?;
    let home = editor.get("/admin/").await?.expect_status(200);
    let home = home.text()?.replace("&#x2f;", "/");
    for path in ["/admin/articles/", "/admin/comments/", "/admin/notices/"] {
        assert!(home.contains(path));
    }
    editor
        .post_form(
            "/admin/notices/add/",
            &[("title", "Meeting"), ("body", "Check in by 10")],
        )
        .await?
        .expect_status(303);
    writer.get("/admin/notices/").await?.expect_status(403);
    #[cfg(feature = "french")]
    assert!(
        editor
            .get("/admin/notices/pages/summary/?lang=fr")
            .await?
            .expect_status(200)
            .text()?
            .contains("Annonces du personnel")
    );

    app.close().await;
    Ok(())
}
