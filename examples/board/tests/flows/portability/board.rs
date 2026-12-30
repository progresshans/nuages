use image::{ImageFormat, Rgba, RgbaImage};
use nuages::{Application, Client, Error, Result};
use serde_json::json;
use std::io::Cursor;

const RESOURCE: &str = "board.articles";
const PUBLISH: &str = "board.publish";

pub(super) struct Published {
    id: i64,
    editor: i64,
    edit_request: String,
    publish_request: String,
    display: String,
    thumbnail: String,
}

async fn login(browser: &mut Client, username: &str, password: &str) -> Result<()> {
    browser
        .post_json(
            "/api/auth/login/",
            json!({"username":username,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(())
}

pub(super) async fn publish(app: &Application, password: &str) -> Result<Published> {
    let mut writer = app.client();
    writer
        .post_form(
            "/auth/signup/",
            &[
                ("username", "writer"),
                ("password", password),
                ("password_confirm", password),
            ],
        )
        .await?
        .expect_status(303);
    login(&mut writer, "writer", password).await?;
    let title = "Board %_? 🌦";
    writer
        .post_form(
            "/articles/new/",
            &[("title", title), ("content", "First draft")],
        )
        .await?
        .expect_status(303);
    let mine = writer.get("/api/mine/").await?.expect_status(200).json()?;
    let draft = &mine["items"][0];
    assert_eq!(draft["author"]["username"], "writer");
    assert_eq!(draft["title"], title);
    assert_eq!(draft["version"], 1);
    assert_eq!(draft["published"], false);
    let id: i64 = draft["id"].as_str().unwrap().parse().unwrap();
    let path = format!("/api/articles/{id}/");

    let account = app.auth()?.create_user("editor", password).await?;
    let mut editor = app.client();
    login(&mut editor, "editor", password).await?;
    editor.get(&path).await?.expect_status(404);
    editor.get("/admin/articles/").await?.expect_status(403);
    app.auth()?
        .provision_staff(account.id, "editors", PUBLISH)
        .await?;
    let refreshed = editor
        .get("/api/session/")
        .await?
        .expect_status(200)
        .json()?;
    assert!(refreshed["user"].is_null());
    login(&mut editor, "editor", password).await?;

    // Both identities retain permission to edit the draft. Exactly one can
    // satisfy the expected version, including under server row-lock contention.
    let (left, right) = tokio::join!(
        writer.patch_json(&path, json!({"version":1,"content":"Author edit"})),
        editor.patch_json(&path, json!({"version":1,"content":"Reviewer edit"})),
    );
    let mut edits = [left?, right?];
    edits.sort_by_key(|response| response.status());
    let [winner, loser] = edits;
    let winner = winner.expect_status(200);
    assert_eq!(loser.expect_status(409).json()?["code"], "stale_version");
    let current = writer.get(&path).await?.expect_status(200).json()?;
    assert_eq!(current["content"], winner.json()?["content"]);
    assert_eq!(current["version"], 2);

    let reviewed = editor
        .patch_json(&path, json!({"version":2,"review_note":"Internal note"}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(reviewed["review_note"], "Internal note");
    assert!(
        writer
            .get(&path)
            .await?
            .expect_status(200)
            .json()?
            .get("review_note")
            .is_none()
    );

    let mut image = Cursor::new(Vec::new());
    RgbaImage::from_pixel(3, 2, Rgba([31, 67, 128, 255]))
        .write_to(&mut image, ImageFormat::Png)
        .unwrap();
    let cover = writer
        .upload(&format!("{path}cover/"), 3, image.get_ref(), "image/png")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(cover["version"], 4);
    let display = cover["display_url"].as_str().unwrap().to_owned();
    let thumbnail = cover["thumbnail_url"].as_str().unwrap().to_owned();
    app.client().get(&display).await?.expect_status(404);
    writer.get(&thumbnail).await?.expect_status(200);

    let published = editor
        .post_form(
            &format!("/admin/articles/{id}/publish/"),
            &[("version", "4")],
        )
        .await?
        .expect_status(303);
    writer
        .patch_json(&path, json!({"version":5,"title":"Late edit"}))
        .await?
        .expect_status(403);
    assert!(
        app.jobs()
            .ok_or(Error::Internal)?
            .notifications()
            .await?
            .is_empty()
    );
    Ok(Published {
        id,
        editor: account.id,
        display,
        thumbnail,
        edit_request: winner.header("x-request-id").unwrap().to_owned(),
        publish_request: published.header("x-request-id").unwrap().to_owned(),
    })
}

pub(super) async fn reopen(app: &Application, saved: Published, password: &str) -> Result<()> {
    let path = format!("/api/articles/{}/", saved.id);
    let mut guest = app.client();
    let article = guest.get(&path).await?.expect_status(200).json()?;
    assert_eq!(article["published"], true);
    assert_eq!(article["version"], 5);
    assert!(article.get("review_note").is_none());

    // A username projection must preserve the published scope, search and
    // page boundaries even though cards omit the body and staff note.
    let page = guest
        .get("/api/articles/?q=Board")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(page["items"][0]["id"], article["id"]);
    assert_eq!(page["items"][0]["author"]["username"], "writer");
    assert!(page["items"][0].get("review_note").is_none());
    assert_eq!(page["has_next"], false);
    let mut tx = app.snapshot().await?;
    let mut cards = tx
        .resource::<board_app::Article>("board.cards")?
        .filter_expr(board_app::Article::TITLE.contains("Board"))
        .order_by_expr(board_app::Article::TITLE.desc());
    let card = json!({"id":article["id"],"title":article["title"],"author":article["author"]});
    let cards_page = cards.page(1).await?;
    assert_eq!(cards_page.items, [card.clone()]);
    assert!(!cards_page.has_next);
    assert_eq!(cards.first().await?, Some(card));
    assert!(cards.page(2).await?.items.is_empty());
    tx.commit().await?;
    for url in [&saved.display, &saved.thumbnail] {
        let response = guest.get(url).await?.expect_status(200);
        let pixels = image::load_from_memory(response.bytes())
            .unwrap()
            .to_rgba8();
        assert_eq!(pixels.get_pixel(0, 0).0, [31, 67, 128, 255]);
    }

    let history = app.audit(RESOURCE, saved.id).await?;
    let revisions: Vec<_> = history.iter().map(|event| event.version).collect();
    assert_eq!(revisions, [Some(1), Some(2), Some(3), Some(4), Some(5)]);
    assert_eq!(history[1].request_id, saved.edit_request);
    let publication = &history[4];
    assert_eq!(publication.request_id, saved.publish_request);
    assert_eq!(publication.action, PUBLISH);
    assert_eq!(publication.actor_id, saved.editor.to_string());
    assert_eq!(publication.fields, ["published"]);

    let jobs = app.jobs().ok_or(Error::Internal)?;
    let (one, two) = tokio::join!(jobs.deliver_one(), jobs.deliver_one());
    assert_ne!(one?, two?);
    let notices = jobs.notifications().await?;
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].resource, RESOURCE);
    assert_eq!(notices[0].object_id, saved.id.to_string());
    assert_eq!(notices[0].action, PUBLISH);
    assert_eq!(notices[0].version, 5);

    let mut editor = app.client();
    login(&mut editor, "editor", password).await?;
    editor
        .delete(&format!("{path}cover/?version=5"))
        .await?
        .expect_status(204);
    guest.get(&saved.display).await?.expect_status(404);
    guest.get(&saved.thumbnail).await?.expect_status(404);
    assert_eq!(
        guest.get(&path).await?.expect_status(200).json()?["version"],
        6
    );
    editor
        .delete(&format!("{path}?version=6"))
        .await?
        .expect_status(204);
    guest.get(&path).await?.expect_status(404);
    app.cleanup().await?;
    Ok(())
}
