//! A private gallery uses integer card links and UUID image owners.
use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
use nuages::{Client, prelude::*};
use serde_json::json;

#[derive(Model)]
#[model(name = "gallery.Photo", table = "gallery_photo")]
struct Photo {
    id: UuidKey<Self>,
    caption: String,
}

#[derive(Model)]
#[model(name = "gallery.Card", table = "gallery_card")]
struct Card {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    owner: Ref<User>,
    #[column(on_delete = Cascade)]
    photo: UuidRef<Photo>,
}

const IMAGE: &str = "/cards/{card}/photos/{photo}/";

async fn owned_card(cmd: &mut Command, id: Key<Card>) -> Result<Card> {
    let card = cmd.get(&QuerySet::<Card>::new(Filter::all()), id).await?;
    if cmd.actor().key_for::<User>() != Some(card.owner.id()) {
        return Err(Error::Forbidden);
    }
    Ok(card)
}

async fn photo_command(ctx: &Context) -> Result<(Command, UuidKey<Photo>)> {
    let mut cmd = ctx.command().await?;
    let card = owned_card(&mut cmd, ctx.path_key::<Card>("card")?).await?;
    let photo = ctx.path_uuid::<Photo>("photo")?;
    if card.photo.id() != photo {
        return Err(Error::NotFound);
    }
    Ok((cmd, photo))
}

fn gallery() -> App {
    let link = Route::get(
        "card",
        "/cards/{card}/",
        || json!({"type":"string"}),
        |ctx| async move {
            let mut cmd = ctx.command().await?;
            let card = owned_card(&mut cmd, ctx.path_key::<Card>("card")?).await?;
            cmd.rollback().await?;
            ctx.json(ctx.url_for(
                "photo",
                &[
                    ("card", &card.id.to_string()),
                    ("photo", &card.photo.id().to_string()),
                ],
            )?)
        },
    );
    let image = Route::image("photo", IMAGE, |ctx| async move {
        let (cmd, photo) = photo_command(&ctx).await?;
        let (bytes, mime) = cmd.image(photo, false).await?;
        Response::image(bytes, mime)
    })
    .uuid("photo");
    let remove = Route::post(
        "remove",
        IMAGE,
        || json!({"type":"object"}),
        || json!({"type":"string","format":"uuid"}),
        |ctx| async move {
            let (mut cmd, photo) = photo_command(&ctx).await?;
            cmd.record(photo, "remove", &[], 3, true).await?;
            cmd.delete(&QuerySet::<Photo>::new(Filter::all()), photo, None)
                .await?;
            cmd.commit().await?;
            ctx.json(photo)
        },
    )
    .uuid("photo");
    App::new("Gallery")
        .connections(1)
        .accounts(Accounts::username())
        .model::<Photo>()
        .model::<Card>()
        .command_images::<Photo>(ImageOptions::default())
        .route(link)
        .route(image)
        .route(remove)
}

fn png(red: u8) -> Vec<u8> {
    let mut bytes = vec![];
    PngEncoder::new(&mut bytes)
        .write_image(&[red, 11, 17, 255], 1, 1, ColorType::Rgba8.into())
        .unwrap();
    bytes
}

fn red(bytes: &[u8]) -> u8 {
    image::load_from_memory(bytes)
        .unwrap()
        .to_rgba8()
        .get_pixel(0, 0)[0]
}

async fn login(client: &mut Client, name: &str, password: &str) -> Result<()> {
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(())
}

fn check_paths(spec: &serde_json::Value) {
    let params = spec["paths"][IMAGE]["get"]["parameters"]
        .as_array()
        .unwrap();
    let path = |name: &str| {
        params
            .iter()
            .find(|p| p["in"] == "path" && p["name"] == name)
            .unwrap()
    };
    assert_eq!(path("photo")["schema"]["format"], "uuid");
    assert_eq!(path("card")["schema"]["pattern"], "^[1-9][0-9]*$");
}

async fn create(
    app: &Application,
    owner: Key<User>,
) -> Result<(Key<Card>, UuidKey<Photo>, UuidKey<Photo>)> {
    let first = app.stage_image(&png(10)).await?;
    let second = app.stage_image(&png(20)).await?;
    let mut cmd = app.command(owner).await?;
    let photo = cmd.insert(vec![Photo::CAPTION.set("sun".into())]).await?.id;
    let other = cmd
        .insert(vec![Photo::CAPTION.set("moon".into())])
        .await?
        .id;
    let card = cmd
        .insert(vec![
            Card::OWNER.set(Ref::new(owner)),
            Card::PHOTO.set(UuidRef::new(photo)),
        ])
        .await?
        .id;
    cmd.attach(photo, first).await?;
    cmd.attach(other, second).await?;
    cmd.record(photo, "create", &["caption"], 1, true).await?;
    cmd.record(card, "create", &["photo"], 1, true).await?;
    cmd.commit().await?;
    Ok((card, photo, other))
}

#[tokio::test]
async fn uuid_attachments_and_events_follow_the_service_transaction() -> Result<()> {
    let dir = tempfile::Builder::new().rand_bytes(24).tempdir()?;
    let project = gallery().project(dir.path())?;
    check_paths(&project.describe());
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = dir.path().file_name().unwrap().to_str().unwrap();
    let actor = app.auth()?.create_user("artist", password).await?;
    let owner = actor.key_for::<User>().unwrap();
    app.auth()?.create_user("visitor", password).await?;
    let (card, photo, other) = create(&app, owner).await?;

    // Both UUID covers retire with their owners. Rollback restores the
    // attached files and the cascading card deletion.
    let mut cmd = app.command(owner).await?;
    assert!(matches!(
        cmd.delete_where(&Photo::query()).await,
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        cmd.delete_many(&Photo::query(), &[(other, None), (photo, None)])
            .await?,
        2
    );
    assert_eq!(cmd.count(&Card::query()).await?, 0);
    cmd.rollback().await?;
    assert_eq!(app.cleanup().await?, 0);

    let mut artist = app.client();
    let mut guest = app.client();
    login(&mut artist, "artist", password).await?;
    let link = artist
        .get(&format!("/cards/{card}/"))
        .await?
        .expect_status(200)
        .json()?;
    let url = link.as_str().unwrap();
    assert_eq!(url, format!("/cards/{card}/photos/{photo}/"));
    guest.get(url).await?.expect_status(401);
    login(&mut guest, "visitor", password).await?;
    guest.get(url).await?.expect_status(403);
    guest.post_json(url, json!({})).await?.expect_status(403);
    artist
        .get(&format!("/cards/0{card}/"))
        .await?
        .expect_status(404);
    for bad in [
        other.to_string(),
        card.to_string(),
        photo.to_string().replace('-', ""),
        "ABCDEFAB-12AB-4EED-8000-AABBCCDDEEFF".into(),
    ] {
        artist
            .get(&format!("/cards/{card}/photos/{bad}/"))
            .await?
            .expect_status(404);
    }
    assert_eq!(red(artist.get(url).await?.expect_status(200).bytes()), 10);
    let replacement = app.stage_image(&png(30)).await?;
    let mut cmd = app.command(owner).await?;
    cmd.attach(photo, replacement).await?;
    cmd.record(photo, "replace", &["image"], 2, true).await?;
    cmd.commit().await?;
    assert_eq!(app.cleanup().await?, 1);

    // A failed audit poisons the whole write, including the cascade and
    // image retirement. The same deletion can then succeed over HTTP.
    let mut cmd = app.command(owner).await?;
    cmd.record(photo, "remove", &[], 3, true).await?;
    cmd.delete(&QuerySet::<Photo>::new(Filter::all()), photo, None)
        .await?;
    assert!(matches!(
        cmd.record(photo, "late", &[], 4, true).await,
        Err(Error::NotFound)
    ));
    assert!(cmd.commit().await.is_err());
    assert_eq!(app.cleanup().await?, 0);
    assert_eq!(red(artist.get(url).await?.expect_status(200).bytes()), 30);
    let deleted = artist.post_json(url, json!({})).await?.expect_status(200);
    assert_eq!(deleted.json()?, photo.to_string());
    artist.get(url).await?.expect_status(404);
    assert_eq!(app.cleanup().await?, 1);
    let (thumb, _) = app.command(owner).await?.image(other, true).await?;
    assert_eq!(red(&thumb), 20);

    let audit = app.audit_key(Photo::NAME, photo).await?;
    assert_eq!(audit.len(), 3);
    assert_eq!(audit[2].request_id, deleted.header("x-request-id").unwrap());
    assert!(app.audit(Photo::NAME, card.get()).await?.is_empty());
    assert_eq!(app.audit_key(Card::NAME, card).await?.len(), 1);
    let jobs = app.jobs().unwrap();
    for _ in 0..4 {
        assert!(jobs.deliver_one().await?);
    }
    assert!(!jobs.deliver_one().await?);
    let events = jobs.notifications().await?;
    assert_eq!(events.len(), 4);
    let delivered = events
        .iter()
        .map(|n| {
            Ok((
                n.resource.as_str(),
                n.object_id.parse::<ObjectId>()?,
                n.action.as_str(),
                n.version,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(
        delivered,
        [
            (Photo::NAME, photo.object_id(), "create", 1),
            (Card::NAME, card.object_id(), "create", 1),
            (Photo::NAME, photo.object_id(), "replace", 2),
            (Photo::NAME, photo.object_id(), "remove", 3),
        ]
    );
    let mut cmd = app.command(owner).await?;
    cmd.delete_many(&Photo::query(), &[(other, None)]).await?;
    cmd.commit().await?;
    assert_eq!(app.cleanup().await?, 1);
    app.close().await;
    Ok(())
}

#[test]
fn database_cascades_cannot_silently_orphan_command_images() -> Result<()> {
    // Card.photo is CASCADE. An image on the parent is safe: deleting a
    // card cannot delete a photo. A DB-driven card deletion, though,
    // cannot retire the image owned by that card.
    let dir = tempfile::tempdir()?;
    let base = || {
        App::new("Cards")
            .accounts(Accounts::username())
            .model::<Photo>()
    };
    let invalid = base()
        .model::<Card>()
        .command_images::<Card>(ImageOptions::default());
    assert!(
        matches!(invalid.project(dir.path()),Err(Error::Schema(reason)) if reason.contains("Card.photo") && reason.contains("Cascade"))
    );
    assert!(!dir.path().join("migrations").exists());
    base()
        .model::<Card>()
        .command_images::<Photo>(ImageOptions::default())
        .project(dir.path())?;
    #[derive(Model)]
    #[model(name = "gallery.Note", table = "gallery_note")]
    struct Note {
        id: Key<Self>,
        #[column(on_delete = SetNull)]
        photo: Option<UuidRef<Photo>>,
    }
    base()
        .model::<Note>()
        .command_images::<Note>(ImageOptions::default())
        .project(dir.path())?;
    Ok(())
}
