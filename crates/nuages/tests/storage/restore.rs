//! ./db rehearse starts this test once per phase. No pool or worker may
//! survive across the database and media snapshot or its restoration.
use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
use nuages::{Project, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, fs, io};

const OPT_IN: Error = Error::Invalid("run through ./db rehearse");
const BEFORE: &str = "../before.json";

fn database_url(seed: bool) -> Result<String> {
    // Each child gets a private cwd named for its temporary database or
    // server role. No existing SQLite file outside the drill is admissible.
    let cwd = env::current_dir()?;
    let run = cwd.parent().ok_or(OPT_IN)?;
    if run.parent() != Some(env::temp_dir().canonicalize()?.as_path())
        || !run
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("nuages-rehearse-"))
    {
        return Err(OPT_IN);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for directory in [run, cwd.as_path()] {
            if directory.metadata()?.permissions().mode() & 0o077 != 0 {
                return Err(OPT_IN);
            }
        }
    }
    if env::var("NUAGES_TEST_ENGINE").as_deref() != Ok("sqlite") {
        let dsn = super::isolated::database_url()?;
        let url = url::Url::parse(&dsn).map_err(|_| OPT_IN)?;
        if cwd.file_name().and_then(|s| s.to_str()) != Some(url.username()) {
            return Err(OPT_IN);
        }
        return Ok(dsn);
    }
    let dsn = env::var("DATABASE_URL").map_err(|_| OPT_IN)?;
    let path = cwd.join("test.sqlite3");
    let file = path.symlink_metadata();
    let valid = if seed {
        file.is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    } else {
        file.is_ok_and(|meta| meta.is_file())
    };
    if !valid
        || !dsn.starts_with("sqlite:///")
        || !dsn.ends_with("/test.sqlite3?mode=rwc")
        || App::new("Drill")
            .database_url(&dsn)
            .project(&cwd)?
            .database_path()
            != Some(path)
    {
        return Err(OPT_IN);
    }
    Ok(dsn)
}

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
    #[column(on_delete = Restrict)]
    photo: UuidRef<Photo>,
}

#[derive(Model)]
#[model(name = "gallery.Card", table = "gallery_card")]
struct NewCard {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    owner: Ref<User>,
    #[column(on_delete = Restrict)]
    photo: UuidRef<Photo>,
    edition: String,
}

fn gallery(url: &str) -> App {
    App::new("Gallery")
        .database_url(url)
        .accounts(Accounts::username())
        .model::<Photo>()
        .command_images::<Photo>(ImageOptions::default())
}

fn previous(url: &str) -> Result<Project> {
    let proof = Route::image("proof", "/cards/{id}/", |ctx| async move {
        let mut cmd = ctx.command().await?;
        let id = ctx.path_key::<Card>("id")?;
        let card = cmd.get(&Query::<Card>::new(Filter::all()), id).await?;
        if !cmd.actor().can("gallery.read")
            || cmd.actor().key_for::<User>() != Some(card.owner.id())
        {
            return Err(Error::Forbidden);
        }
        let (bytes, mime) = cmd.image(card.photo.id(), false).await?;
        Response::image(bytes, mime)
    });
    gallery(url).model::<Card>().route(proof).project(".")
}

// Independent observations kept outside both application trees. No password,
// cookie or connection string is written here.
#[derive(Serialize, Deserialize)]
struct Before {
    status: String,
    owner: Key<User>,
    card: Key<Card>,
    retired: Key<Card>,
    photo: UuidKey<Photo>,
    request: String,
    event: i64,
    display: String,
    thumbnail: String,
}

async fn status(project: &Project) -> Result<String> {
    let status = project.migration_command("status").await?;
    assert!(!status.is_empty() && status.lines().all(|l| l.contains(" applied ")));
    assert_eq!(
        project.migration_command("plan").await?,
        "No pending migrations."
    );
    Ok(status)
}

fn png(red: u8) -> Vec<u8> {
    let mut bytes = vec![];
    PngEncoder::new(&mut bytes)
        .write_image(&[red, 47, 63, 255], 1, 1, ColorType::Rgba8.into())
        .unwrap();
    bytes
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

async fn seed(url: &str, password: &str) -> Result<()> {
    // Cards were introduced after photos. Verify the entire predecessor
    // chain and both sets of applied checksums on the recovered instance.
    let first = gallery(url).project(".")?;
    assert!(first.migrations().make()?.is_some());
    first.migration_command("apply").await?;
    let project = previous(url)?;
    assert!(project.migrations().make()?.is_some());
    project.migration_command("apply").await?;
    let status = status(&project).await?;
    let app = project.start().await?;
    let auth = app.auth()?;
    let artist = auth.create_user("artist", password).await?;
    let owner = artist.key_for::<User>().unwrap();
    auth.create_user("visitor", password).await?;
    auth.provision_staff(artist.id, "studio", "gallery.read")
        .await?;
    auth.set_permission("studio", "gallery.print", true).await?;

    let image = app.stage_image(&png(10)).await?;
    let mut cmd = app.command(owner).await?;
    let photo = cmd
        .insert(vec![Photo::CAPTION.set("첫눈 ❄".into())])
        .await?
        .id;
    let card_values = || {
        vec![
            Card::OWNER.set(Ref::new(owner)),
            Card::PHOTO.set(UuidRef::new(photo)),
        ]
    };
    let card = cmd.insert(card_values()).await?.id;
    let retired = cmd.insert(card_values()).await?.id;
    assert!(retired > card);
    cmd.delete(&Query::<Card>::new(Filter::all()), retired, None)
        .await?;
    cmd.attach(photo, image).await?;
    let request = cmd.request_id().to_owned();
    cmd.record(photo, "create", &["caption"], 1, true).await?;
    cmd.record(card, "issue", &["photo"], 1, true).await?;
    cmd.commit().await?;
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].object_id, photo.to_string());
    let display = digest(&app.command(owner).await?.image(photo, false).await?.0);
    let thumbnail = digest(&app.command(owner).await?.image(photo, true).await?.0);
    app.close().await;
    let before = Before {
        status,
        owner,
        card,
        retired,
        photo,
        request,
        event: notices[0].event_id,
        display,
        thumbnail,
    };
    serde_json::to_writer(fs::File::create_new(BEFORE)?, &before)?;
    Ok(())
}

async fn advanced(url: &str, before: &Before, upgrade: bool) -> Result<()> {
    let project = gallery(url).model::<NewCard>().project(".")?;
    if upgrade {
        let edit = Upgrade::fill::<NewCard>("edition", "초판");
        assert!(project.migrations().make_with(&[edit])?.is_some());
        assert!(
            project
                .migration_command("plan")
                .await?
                .contains("irreversible")
        );
        project.migration_command("apply").await?;
        for operation in ["plan-reverse", "revert"] {
            assert!(matches!(project.migration_command(operation).await,
                Err(Error::Schema(reason)) if reason.contains("irreversible")));
        }
    }
    let after = status(&project).await?;
    assert!(after.starts_with(&before.status) && after != before.status);
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let card = tx.one(&Query::<NewCard>::new(Filter::all())).await?;
    assert_eq!(card.id.get(), before.card.get());
    assert_eq!(card.owner.id(), before.owner);
    assert_eq!(card.photo.id(), before.photo);
    assert_eq!(card.edition, "초판");
    tx.rollback().await?;
    if upgrade {
        // Change data, grants and files after backup. A late copy from
        // this directory or a restore in place must now fail validation.
        app.auth()?
            .set_permission("studio", "gallery.print", false)
            .await?;
        let replacement = app.stage_image(&png(200)).await?;
        let mut cmd = app.command(before.owner).await?;
        cmd.attach(before.photo, replacement).await?;
        cmd.record(before.photo, "replace", &["image"], 2, true)
            .await?;
        cmd.commit().await?;
        assert_eq!(app.cleanup().await?, 1);
    }
    let cmd = app.command(before.owner).await?;
    assert!(!cmd.actor().can("gallery.print"));
    let (image, _) = cmd.image(before.photo, false).await?;
    assert_eq!(
        image::load_from_memory(&image).unwrap().to_rgba8()[(0, 0)][0],
        200
    );
    let audit = app.audit_key(Photo::NAME, before.photo).await?;
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[1].action, "replace");
    assert_eq!(app.jobs().unwrap().notifications().await?.len(), 1);
    app.close().await;
    Ok(())
}

async fn check_access(app: &Application, before: &Before, password: &str) -> Result<()> {
    let auth = app.auth()?;
    let artist = auth.find_user("artist").await?;
    let visitor = auth.find_user("visitor").await?;
    assert_eq!(artist.key_for::<User>(), Some(before.owner));
    assert!(artist.is_staff() && artist.can("gallery.read") && artist.can("gallery.print"));
    assert!(!visitor.is_staff() && !visitor.can("gallery.read"));
    // Reconcile the grant revoked after this snapshot and invalidate
    // previous sessions and reset tokens before allowing fresh logins.
    auth.set_permission("studio", "gallery.print", false)
        .await?;
    auth.revoke_all(artist.id).await?;
    auth.revoke_all(visitor.id).await?;
    let cmd = app.command(before.owner).await?;
    assert!(!cmd.actor().can("gallery.print"));
    let (thumb, _) = cmd.image(before.photo, true).await?;
    assert_eq!(digest(&thumb), before.thumbnail);
    let path = format!("/cards/{}/", before.card);
    app.client().get(&path).await?.expect_status(401);
    for (name, status) in [("visitor", 403), ("artist", 200)] {
        let mut client = app.client();
        client
            .post_json(
                "/api/auth/login/",
                json!({"username":name, "password":password}),
            )
            .await?
            .expect_status(200);
        let response = client.get(&path).await?.expect_status(status);
        if status == 200 {
            assert_eq!(digest(response.bytes()), before.display);
        }
    }
    Ok(())
}

async fn restored(url: &str, before: &Before, password: &str) -> Result<()> {
    let project = previous(url)?;
    assert_eq!(status(&project).await?, before.status);
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let card = tx.one(&Query::<Card>::new(Filter::all())).await?;
    let photos = Query::<Photo>::new(Filter::all());
    let photo = tx.one(&photos).await?;
    assert_eq!(card.id, before.card);
    assert_eq!(card.owner.id(), before.owner);
    assert_eq!(card.photo.id(), before.photo);
    assert_eq!(photo.id, before.photo);
    assert_eq!(photo.caption, "첫눈 ❄");
    assert!(matches!(
        tx.delete(&photos, photo.id, None).await,
        Err(Error::Constraint)
    ));
    tx.rollback().await?;
    check_access(&app, before, password).await?;
    let audit = app.audit_key(Photo::NAME, photo.id).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].request_id, before.request);
    assert_eq!(audit[0].actor_id, before.owner.to_string());
    assert_eq!(audit[0].action, "create");
    let issued = app.audit_key(Card::NAME, card.id).await?;
    assert_eq!(issued.len(), 1);
    assert_eq!(issued[0].request_id, before.request);
    assert_eq!(issued[0].action, "issue");

    // No new job was enqueued on the restored app. Resume just the
    // outstanding event and preserve the earlier receipt exactly once.
    let jobs = app.jobs().unwrap();
    assert_eq!(jobs.notifications().await?.len(), 1);
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    assert_eq!(notices.len(), 2);
    assert_eq!(notices[0].event_id, before.event);
    assert_eq!(notices[0].object_id, before.photo.to_string());
    assert_eq!(notices[1].object_id, before.card.to_string());
    assert_eq!(notices[1].action, "issue");

    // A max(id) reconstruction would reuse the deleted card number.
    let mut tx = app.transaction().await?;
    let next = tx
        .insert(vec![
            Card::OWNER.set(card.owner),
            Card::PHOTO.set(card.photo),
        ])
        .await?;
    assert!(next.id > before.retired);
    tx.commit().await?;
    app.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "run ./db rehearse sqlite pg mysql"]
async fn rehearse() -> Result<()> {
    let step = env::var("NUAGES_REHEARSE_STEP").map_err(|_| OPT_IN)?;
    let password = env::var("NUAGES_REHEARSE_PASSWORD").map_err(|_| OPT_IN)?;
    if password.len() != 40 || !password.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OPT_IN);
    }
    let url = database_url(step == "seed")?;
    if step == "seed" {
        return seed(&url, &password).await;
    }
    let before = serde_json::from_reader(fs::File::open(BEFORE)?)?;
    match step.as_str() {
        "upgrade" => advanced(&url, &before, true).await,
        "check-source" => advanced(&url, &before, false).await,
        "check-restore" => restored(&url, &before, &password).await,
        _ => Err(OPT_IN),
    }
}
