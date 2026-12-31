#![cfg(feature = "images")]

use image::{ColorType, ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
use nuages::{Error, Result};
use serde_json::{Value, json};

const ORIGIN: &str = "http://localhost:8000";

fn png(red: u8) -> Vec<u8> {
    let pixels = RgbaImage::from_pixel(4, 2, Rgba([red, 20, 30, 255]));
    let mut output = Vec::new();
    PngEncoder::new(&mut output)
        .write_image(pixels.as_raw(), 4, 2, ColorType::Rgba8.into())
        .unwrap();
    output
}

fn urls(metadata: &Value) -> [&str; 2] {
    ["display_url", "thumbnail_url"].map(|name| metadata[name].as_str().expect("image URL"))
}

#[tokio::test]
async fn only_authorized_current_covers_are_visible_across_replacement_and_publication()
-> Result<()> {
    let dir = tempfile::Builder::new().rand_bytes(32).tempdir()?;
    let project = board_app::app().origin(ORIGIN).project(dir.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut author = app.client();
    let mut reader = app.client();
    let mut visitor = app.client();
    // No fixture password or privileged login endpoint in the application.
    let password = dir
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::Internal)?;
    app.auth()?.create_user("author", password).await?;
    let other = app.auth()?.create_user("reader", password).await?;
    let credentials = |username: &str| json!({"username":username, "password":password});
    author
        .post_json("/api/auth/login/", credentials("author"))
        .await?
        .expect_status(200);
    reader
        .post_json("/api/auth/login/", credentials("reader"))
        .await?
        .expect_status(200);

    let draft = author
        .post_json("/api/articles/", json!({"title":"One","content":"hi"}))
        .await?
        .expect_status(201)
        .json()?;
    let article = format!("/api/articles/{}/", draft["id"].as_str().unwrap());
    let cover = format!("{article}cover/");
    assert_eq!(draft["version"], 1);
    let first = png(11);
    let next = png(222);

    // The API checks the CSRF header before attempting to parse multipart.
    let rejected = author
        .raw(
            "POST",
            &cover,
            &[
                ("origin", ORIGIN),
                ("content-type", "multipart/form-data; boundary=bad"),
            ],
            b"not a multipart stream",
        )
        .await?
        .expect_status(403);
    assert_eq!(rejected.json()?["code"], "csrf_failed");
    author
        .upload(&cover, 1, b"<svg/>", "image/png")
        .await?
        .expect_status(415);
    assert_eq!(
        author.get(&article).await?.expect_status(200).json()?["version"],
        1
    );

    let original = author
        .upload(&cover, 1, &first, "image/png")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(original["version"], 2);
    assert!(original["id"].is_string());
    reader.get(&cover).await?.expect_status(404);
    reader
        .upload(&cover, 2, &next, "image/png")
        .await?
        .expect_status(404);
    for url in urls(&original) {
        visitor.get(url).await?.expect_status(404);
        reader.get(url).await?.expect_status(404);
        let response = author.get(url).await?.expect_status(200);
        assert_eq!(response.header("content-type"), Some("image/png"));
        assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
        assert!(
            response
                .header("cache-control")
                .is_some_and(|s| s.contains("no-store"))
        );
        let pixels = image::load_from_memory(response.bytes())
            .unwrap()
            .to_rgba8();
        assert_eq!(pixels.get_pixel(0, 0)[0], 11);
    }

    author
        .upload(&cover, 1, &next, "image/png")
        .await?
        .expect_status(409);
    let unchanged = author.get(&cover).await?.expect_status(200).json()?;
    assert_eq!(unchanged["id"], original["id"]);
    assert_eq!(unchanged["version"], 2);
    let replaced = author
        .upload(&cover, 2, &next, "image/png")
        .await?
        .expect_status(200)
        .json()?;
    assert_ne!(original["id"], replaced["id"]);
    assert_eq!(replaced["version"], 3);
    for url in urls(&original) {
        author.get(url).await?.expect_status(404);
    }
    author
        .delete(&format!("{cover}?version=2"))
        .await?
        .expect_status(409);
    assert_eq!(
        author.get(&cover).await?.expect_status(200).json()?["id"],
        replaced["id"]
    );
    author
        .delete(&format!("{cover}?version=3"))
        .await?
        .expect_status(204);
    author.get(&cover).await?.expect_status(404);
    for url in urls(&replaced) {
        author.get(url).await?.expect_status(404);
    }
    assert_eq!(
        author.get(&article).await?.expect_status(200).json()?["version"],
        4
    );

    // Elevation invalidates the reader's session. Only a fresh login can use
    // the editor permission. Publication changes both image and write access.
    let final_cover = author
        .upload(&cover, 4, &next, "image/png")
        .await?
        .expect_status(200)
        .json()?;
    app.auth()?
        .provision_staff(other.id, "editors", "board.publish")
        .await?;
    reader.get(&cover).await?.expect_status(404);
    let mut editor = app.client();
    editor
        .post_json("/api/auth/login/", credentials("reader"))
        .await?
        .expect_status(200);
    editor.get(&cover).await?.expect_status(200);
    #[cfg(feature = "html")]
    {
        let admin = format!("/admin/articles/{}/", draft["id"].as_str().unwrap());
        let preview = format!(
            "{admin}cover/{}/thumb/",
            final_cover["id"].as_str().unwrap()
        );
        let detail = editor.get(&admin).await?.expect_status(200);
        let html = detail.text()?.replace("&#x2f;", "/");
        assert!(html.contains(&preview));
        assert!(html.contains(&format!("action=\"{admin}cover/\"")));
        // The author can edit the draft but has no staff permissions.
        author.get(&preview).await?.expect_status(403);
        editor.get(&preview).await?.expect_status(200);
    }
    let published = editor
        .post_json(&format!("{article}publish/"), json!({"version":5}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(published["version"], 6);
    assert_eq!(
        visitor.get(&cover).await?.expect_status(200).json()?["id"],
        final_cover["id"]
    );
    for url in urls(&final_cover) {
        let response = visitor.get(url).await?.expect_status(200);
        let pixels = image::load_from_memory(response.bytes())
            .unwrap()
            .to_rgba8();
        assert_eq!(pixels.get_pixel(0, 0)[0], 222);
    }
    author
        .upload(&cover, 5, &first, "image/png")
        .await?
        .expect_status(403);
    author
        .delete(&format!("{cover}?version=6"))
        .await?
        .expect_status(403);
    editor
        .delete(&format!("{article}?version=6"))
        .await?
        .expect_status(204);
    for url in urls(&final_cover) {
        visitor.get(url).await?.expect_status(404);
    }
    app.cleanup().await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn a_cover_survives_route_renames_and_retires_on_delete_through_another_route() -> Result<()>
{
    use nuages::prelude::*;

    #[derive(Model)]
    #[model(name = "gallery.Entry", table = "gallery_entry")]
    #[schema(fields(id, title, version))]
    struct Entry {
        id: Key<Entry>,
        title: String,
        version: Revision,
    }

    impl Policy for Entry {
        fn scope(_: Option<&Actor>) -> Filter<Self> {
            Filter::all()
        }
        fn can_create(_: &Actor) -> bool {
            true
        }
        fn allows(&self, _: &Actor, _: Action) -> bool {
            true
        }
    }
    let dir = tempfile::Builder::new().rand_bytes(32).tempdir()?;
    let project = |name: &'static str| {
        App::new("Gallery")
            .accounts(Accounts::username())
            .mount(
                Resource::<Entry>::new()
                    .name(name)
                    .api("/featured/")
                    .cover(ImageOptions::default()),
            )
            .mount(Resource::<Entry>::new().name("entries").api("/entries/"))
            .project(dir.path())
    };
    let initial = project("original")?;
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    let app = initial.start().await?;
    let password = dir.path().file_name().unwrap().to_str().unwrap();
    let credentials = json!({"username":"artist","password":password});
    app.auth()?.create_user("artist", password).await?;
    let mut client = app.client();
    client
        .post_json("/api/auth/login/", credentials.clone())
        .await?
        .expect_status(200);
    let entry = client
        .post_json("/entries/", json!({"title":"Sky"}))
        .await?
        .expect_status(201)
        .json()?;
    let id = entry["id"].as_str().unwrap();
    let path = format!("/featured/{id}/cover/");
    let file = client
        .upload(&path, 1, &png(128), "image/png")
        .await?
        .expect_status(200)
        .json()?;
    drop(client);
    app.close().await;

    let renamed = project("renamed")?;
    let app = renamed.start().await?;
    let mut client = app.client();
    client
        .post_json("/api/auth/login/", credentials)
        .await?
        .expect_status(200);
    assert_eq!(
        client.get(&path).await?.expect_status(200).json()?["id"],
        file["id"]
    );
    client
        .delete(&format!("/entries/{id}/?version=2"))
        .await?
        .expect_status(204);
    app.cleanup().await?;
    app.close().await;
    let db = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(renamed.database_path().expect("local SQLite"))
            .read_only(true),
    )
    .await?;
    let attached: i64 = sqlx::query_scalar("SELECT count(*) FROM nuages_media")
        .fetch_one(&db)
        .await?;
    assert_eq!(attached, 0);
    db.close().await;
    Ok(())
}
