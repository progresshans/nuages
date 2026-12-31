//! Add one consumer feature to an existing database and exercise both readers.
#[path = "../../examples/discussion/comments.rs"]
mod comments;
#[path = "../../../desk-kit/tests/support/history.rs"]
mod desk_history;
#[path = "../../../desk-kit/tests/support/receipts.rs"]
mod receipts;

use comments::{app as desk_app, without_desk};
use nuages::{Application, Client, Result, UuidKey, data::AppMigration};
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
    let digest = "/discussions/";
    guest.get(digest).await?.expect_status(401);
    for (client, should_see) in [(&mut *writer, false), (&mut *editor, true)] {
        let page = client
            .get("/discussions/?lang=en")
            .await?
            .expect_status(200);
        assert_eq!(page.text()?.contains("Edited &lt;reply&gt;"), should_see);
        assert!(page.text()?.contains(if should_see {
            "View thread (1)"
        } else {
            "View thread (0)"
        }));
        assert!(!page.text()?.contains("staff only"));
    }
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

async fn digest(app: &Application, writer: &mut Client, editor: &mut Client) -> Result<()> {
    for title in ["Second story", "Quiet story", "Not published"] {
        let draft = writer
            .post_json("/api/articles/", json!({"title":title,"content":"Details"}))
            .await?
            .expect_status(201)
            .json()?;
        if title != "Not published" {
            let id = draft["id"].as_str().unwrap();
            editor
                .post_json(
                    &format!("/api/articles/{id}/publish/"),
                    json!({"version":1}),
                )
                .await?
                .expect_status(200);
        }
    }
    let tags = "/api/tags/";
    let links = "/api/article-tags/";
    let link = |post: &str, tag: &str| json!({"post_id":post,"tag_id":tag});
    writer
        .post_json(tags, json!({"name":"Reader"}))
        .await?
        .expect_status(403);
    editor
        .post_form("/admin/tags/add/", &[("name", "  Rust  ")])
        .await?
        .expect_status(303);
    editor
        .post_json(tags, json!({"name":"<news>"}))
        .await?
        .expect_status(201);
    writer
        .post_json(links, link("1", "1"))
        .await?
        .expect_status(403);
    editor
        .post_json(links, link("4", "1"))
        .await?
        .expect_status(422);
    editor
        .post_form(
            "/admin/article-tags/add/",
            &[("post_id", "1"), ("tag_id", "1")],
        )
        .await?
        .expect_status(303);
    for pair in [link("1", "2"), link("2", "1")] {
        editor.post_json(links, pair).await?.expect_status(201);
    }
    editor
        .post_json(links, link("1", "1"))
        .await?
        .expect_status(409);
    let listed = app
        .client()
        .get("/api/articles/1/tags/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(listed["items"].as_array().unwrap().len(), 2);
    assert!(
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["tag"] == json!({"id":"1","name":"Rust"}))
    );
    for name in ["Cargo", "Queries", "Forms", "Outside preview"] {
        let tag = editor
            .post_json(tags, json!({"name":name}))
            .await?
            .expect_status(201)
            .json()?;
        editor
            .post_json(links, link("1", tag["id"].as_str().unwrap()))
            .await?
            .expect_status(201);
    }
    for (post, body) in [("1", "Middle"), ("1", "Newest"), ("2", "Separate reply")] {
        writer
            .post_json("/api/comments/", json!({"post_id":post,"body":body}))
            .await?
            .expect_status(201);
    }
    let screen = writer
        .get("/discussions/?lang=en")
        .await?
        .expect_status(200);
    let text = screen.text()?;
    for title in ["First story", "Second story", "Quiet story"] {
        assert_eq!(text.matches(title).count(), 1);
    }
    assert!(!text.contains("Not published") && !text.contains("staff only"));
    assert_eq!(text.matches("#Rust").count(), 2);
    assert!(text.contains("#&lt;news&gt;") && !text.contains("Edited &lt;reply&gt;"));
    let (second, first) = text.split_once("First story").unwrap();
    assert!(second.contains("Separate reply") && !second.contains("Newest"));
    assert!(first.find("Newest").unwrap() < first.find("Middle").unwrap());
    assert!(first.contains("All comments (3)"));
    assert!(first.contains("#Forms") && !text.contains("Outside preview"));
    assert_eq!(text.matches("All tags").count(), 1);
    let urls = text.replace("&#x2f;", "/");
    for url in [
        "/articles/1/",
        "/articles/1/comments/",
        "/api/articles/1/tags/",
    ] {
        assert!(
            urls.contains(&format!(r#"href="{url}""#)),
            "missing link to {url}"
        );
    }
    assert!(second.contains("View thread (1)"));
    assert!(second.contains("View thread (0)"));
    let empty = writer.get("/discussions/?page=2").await?.expect_status(200);
    assert!(!empty.text()?.contains("First story") && !empty.text()?.contains("#Rust"));
    let unlink = "/api/article-tags/1/?version=1";
    writer.delete(unlink).await?.expect_status(403);
    editor.delete(unlink).await?.expect_status(204);
    let after = writer.get("/discussions/").await?.expect_status(200);
    assert_eq!(after.text()?.matches("#Rust").count(), 1);
    assert_eq!(app.audit("board.article_tags", 1).await?.len(), 2);
    assert_eq!(app.audit("board.tags", 1).await?.len(), 1);
    Ok(())
}

async fn feed(app: &Application, writer: &mut Client, editor: &mut Client) -> Result<()> {
    let path = "/api/articles/1/comments/feed/";
    let first = writer.get(path).await?.expect_status(200).json()?;
    let rows = first["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], "3");
    assert_eq!(rows[1]["id"], "2");
    assert!(rows[0].get("hidden").is_none());
    assert_eq!(rows[0]["author"]["username"], "writer");
    assert_eq!(rows[0]["post"], json!({"id":"1","title":"First story"}));
    let token = first["next"].as_str().unwrap();
    let after = format!("{path}?after={token}");
    let last = writer.get(&after).await?.expect_status(200).json()?;
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["items"][0]["id"], "1");
    assert!(last["next"].is_null());
    // Anonymous readers share the writer's SQL scope, but not the token.
    app.client().get(&after).await?.expect_status(400);
    writer
        .get(&format!("/api/articles/2/comments/feed/?after={token}"))
        .await?
        .expect_status(400);
    writer
        .get(&format!("{path}?page=2"))
        .await?
        .expect_status(400);

    // Replaying a valid position must observe changes in moderation.
    editor
        .post_json("/api/comments/1/hide/", json!({"version":4}))
        .await?
        .expect_status(200);
    assert_eq!(
        writer.get(&after).await?.expect_status(200).json()?,
        json!({"items": [], "next": null})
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
    let extended =
        comments::with_feed(nuages::data::CursorKey::generate()?).project(root.path())?;
    let after = extended.describe();
    let feed_route = &after["paths"]["/api/articles/{id}/comments/feed/"]["get"];
    let params = feed_route["parameters"].as_array().unwrap();
    assert!(params.iter().any(|p| p["name"] == "after"));
    assert!(!params.iter().any(|p| p["name"] == "page"));
    let schema = &feed_route["responses"]["200"]["content"]["application/json"]["schema"];
    assert!(schema["properties"].get("next").is_some());
    assert!(
        schema["properties"]["items"]["items"]["properties"]
            .get("hidden")
            .is_none()
    );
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
    let files = extended.migrations();
    files.make_app(&AppMigration::new("board", "discussion"))?;
    files.make_app(&AppMigration::new("desk", "notices"))?;
    extended.migration_app("apply", "desk", "notices").await?;
    let waiting = extended.migration_command("status").await?;
    assert!(
        waiting
            .lines()
            .any(|row| row.contains("pending") && row.contains("board.discussion"))
    );
    extended.migration_command("apply").await?;
    let app = extended.start().await?;
    let mut writer = login(&app, "writer", &password).await?;
    let mut editor = login(&app, "editor", &password).await?;
    add_thread(&mut writer, &mut editor).await?;
    moderate(&app, &mut writer, &mut editor).await?;
    digest(&app, &mut writer, &mut editor).await?;
    feed(&app, &mut writer, &mut editor).await?;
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
    for path in [
        "/admin/articles/",
        "/admin/comments/",
        "/admin/tags/",
        "/admin/article-tags/",
        "/admin/notices/",
    ] {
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

    receipts::exercise(&app, &mut editor, &mut writer).await?;
    app.close().await;
    Ok(())
}
