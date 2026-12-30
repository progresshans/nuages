//! ./db rehearse starts this test once per phase. No pool or worker may
//! survive across the database and media snapshot or its restoration.
#![cfg(feature = "files")]
use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
use nuages::{
    Client, Project,
    prelude::*,
    tasks::{Outcome, Resolution, Retry, State, Task, TaskContext, TaskKey},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    time::Duration,
};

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

const SEND: Action = Action::named("gallery.send");
const PRESS: TaskKey = TaskKey::new("gallery.press", 1);
const RECEIPTS: &str = "../press.log";
const MARKER: &str = ".local/files/store-id";

#[derive(Model)]
#[model(name = "gallery.Proof", table = "gallery_proof", audit = Required)]
#[schema(fields(id, title, submitted(read_only), version))]
struct Proof {
    id: UuidKey<Self>,
    title: String,
    #[column(default = false)]
    submitted: bool,
    version: Revision,
}

impl Policy for Proof {
    // Titles and previews are public. Print masters are restricted separately.
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }
    fn can_create(actor: &Actor) -> bool {
        actor.can("gallery.print")
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        Self::can_create(actor) && (action == Action::Edit || (action == SEND && !self.submitted))
    }
}

// The simulated print shop accepts a file but loses its acknowledgement.
// Its append-only receipts live outside both application trees and backups.
async fn press(ctx: TaskContext) -> Outcome {
    let Ok(files) = ctx.attachments("master").await else {
        return Outcome::Stop;
    };
    let [master] = files.as_slice() else {
        return Outcome::Stop;
    };
    let Ok(mut sink) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(RECEIPTS)
    else {
        return Outcome::Stop;
    };
    if writeln!(sink, "{} {}", ctx.id(), digest(&master.bytes)).is_err() {
        return Outcome::Stop;
    }
    Outcome::Unknown
}

fn gallery(url: &str) -> App {
    App::new("Gallery")
        .database_url(url)
        .accounts(Accounts::username())
        .model::<Photo>()
        .command_images::<Photo>(ImageOptions {
            display_edge: 4,
            thumb_edge: 2,
            ..ImageOptions::default()
        })
        .mount(
            Resource::<Proof>::new()
                .name("gallery.proofs")
                .api("/api/proofs/")
                .attachment(Attachment::new("preview", 1, 256, |_, _| true))
                .attachment(Attachment::new("master", 1, 256, |_, actor| {
                    actor.is_some_and(Proof::can_create)
                }))
                .action(SEND, "send", |_| Ok(vec![Proof::SUBMITTED.set(true)]))
                .enqueue(SEND, PRESS),
        )
        .task(Task::external(
            PRESS,
            Retry::new(2, Duration::from_secs(1), Duration::from_secs(2)),
            press,
        ))
}

fn previous(url: &str) -> Result<Project> {
    let proof = Route::image("proof", "/cards/{id}/", |ctx| async move {
        let mut cmd = ctx.command().await?;
        let id = ctx.path_key::<Card>("id")?;
        let card = cmd.get(&QuerySet::<Card>::new(Filter::all()), id).await?;
        if !cmd.actor().can("gallery.read")
            || cmd.actor().key_for::<User>() != Some(card.owner.id())
        {
            return Err(Error::Forbidden);
        }
        let thumb = ctx.query::<bool>("thumbnail")?.unwrap_or(false);
        let (bytes, mime) = cmd.image(card.photo.id(), thumb).await?;
        Response::image(bytes, mime)
    })
    .query(QueryParam::boolean("thumbnail"));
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
    store: String,
    early: PrintOrder,
    late: PrintOrder,
}

#[derive(Serialize, Deserialize)]
struct PrintOrder {
    proof: UuidKey<Proof>,
    master: Document,
    preview: Document,
    task: String,
    request: String,
}

#[derive(Serialize, Deserialize)]
struct Document {
    url: String,
    hash: String,
}

fn file_url<'a>(listing: &'a Value, slot: &str) -> &'a str {
    listing["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["slot"] == slot)
        .unwrap()["url"]
        .as_str()
        .unwrap()
}

impl Document {
    async fn check(&self, reader: &mut Client) -> Result<()> {
        let file = reader.get(&self.url).await?.expect_status(200);
        assert_eq!(digest(file.bytes()), self.hash);
        Ok(())
    }
}

async fn login(app: &Application, username: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":username,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn order(
    app: &Application,
    client: &mut Client,
    title: &str,
    data: &[u8],
) -> Result<PrintOrder> {
    let row = client
        .post_json("/api/proofs/", json!({"title":title}))
        .await?
        .expect_status(201)
        .json()?;
    let proof: UuidKey<Proof> = row["id"].as_str().unwrap().parse()?;
    let detail = format!("/api/proofs/{proof}/");
    let preview = format!("Preview of {title}");
    let saved = client
        .upload_files(
            &format!("{detail}files/"),
            1,
            &[
                ("master", "proof.bin", data),
                ("preview", "preview.txt", preview.as_bytes()),
            ],
        )
        .await?
        .expect_status(200)
        .json()?;
    let master = Document {
        url: file_url(&saved, "master").into(),
        hash: digest(data),
    };
    let preview = Document {
        url: file_url(&saved, "preview").into(),
        hash: digest(preview.as_bytes()),
    };
    master.check(client).await?;
    let mut guest = app.client();
    preview.check(&mut guest).await?;
    guest.get(&master.url).await?.expect_status(404);
    client
        .post_json(&format!("{detail}send/"), json!({"version":2}))
        .await?
        .expect_status(200);
    let audit = app.audit_key("gallery.proofs", proof).await?;
    assert_eq!(audit.len(), 3);
    assert_eq!(audit[1].action, "files.set");
    assert_eq!(audit[2].action, SEND.name());
    let request = audit[2].request_id.clone();
    let record = app
        .tasks()
        .list()
        .await?
        .into_iter()
        .find(|row| row.request_id.as_ref() == Some(&request))
        .unwrap();
    assert_eq!(record.state, State::Queued);
    assert_eq!(record.name, PRESS.name);
    Ok(PrintOrder {
        proof,
        master,
        preview,
        task: record.id,
        request,
    })
}

fn check_receipts(before: &Before) -> Result<()> {
    assert_eq!(
        fs::read_to_string(RECEIPTS)?,
        format!(
            "{} {}\n{} {}\n",
            before.early.task, before.early.master.hash, before.late.task, before.late.master.hash
        )
    );
    Ok(())
}

// One ambiguous task and one queued task at backup time. An external
// acceptance that postdates the backup is invisible to the restored DB.
async fn reconcile(app: &Application, before: &Before, restoring: bool) -> Result<()> {
    let tasks = app.tasks();
    assert_eq!(tasks.list().await?.len(), 2);
    let first = tasks.get(&before.early.task).await?;
    let queued = tasks.get(&before.late.task).await?;
    assert_eq!((first.state, first.attempts), (State::Unknown, 1));
    assert_eq!((queued.state, queued.attempts), (State::Queued, 0));
    assert_eq!(first.request_id.as_ref(), Some(&before.early.request));
    assert_eq!(queued.request_id.as_ref(), Some(&before.late.request));
    if !restoring {
        // Only the original instance may submit the second order.
        assert!(tasks.run_one().await?);
    }
    check_receipts(before)?;
    if restoring {
        assert!(matches!(
            tasks.replay(&first).await,
            Err(Error::Conflict("task_state"))
        ));
        assert!(matches!(
            tasks.stop(&first).await,
            Err(Error::Conflict("task_state"))
        ));
        assert!(matches!(
            tasks.resolve(&queued, Resolution::Delivered).await,
            Err(Error::Conflict("task_state"))
        ));
        // No external attempt exists in this snapshot. Stop the queued
        // copy and retain the independent receipt instead of replaying it.
        tasks.stop(&queued).await?;
        let held = tasks.get(&queued.id).await?;
        assert_eq!((held.state, held.attempts), (State::Stopped, 0));
        assert_eq!(
            tasks.history(&held.id).await?.last().unwrap().reason,
            "operator_stop"
        );
        // Once the queued copy is held, the remaining ambiguous order
        // must not be claimed or silently marked as delivered.
        assert!(!tasks.run_one().await?);
        let pending = tasks.get(&first.id).await?;
        assert_eq!((pending.state, pending.attempts), (State::Unknown, 1));
        check_receipts(before)?;
    } else {
        tasks
            .resolve(&tasks.get(&queued.id).await?, Resolution::Delivered)
            .await?;
    }
    tasks.resolve(&first, Resolution::Delivered).await?;
    // A stale operator decision cannot overturn the verified receipt.
    assert!(matches!(
        tasks.resolve(&first, Resolution::NotDelivered).await,
        Err(Error::StaleVersion)
    ));
    assert_eq!(tasks.get(&first.id).await?.state, State::Done);
    let history = tasks.history(&first.id).await?;
    assert_eq!(
        history.iter().map(|step| step.state).collect::<Vec<_>>(),
        [State::Queued, State::Running, State::Unknown, State::Done]
    );
    assert!(!tasks.run_one().await?);
    check_receipts(before)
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
    // A single pixel would generate identical display and thumbnail files.
    PngEncoder::new(&mut bytes)
        .write_image(&[red, 47, 63, 255].repeat(8), 4, 2, ColorType::Rgba8.into())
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
    // The editor keeps access through a different group after the artist loses it.
    let editor = auth.create_user("editor", password).await?;
    auth.provision_staff(editor.id, "press", "gallery.print")
        .await?;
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
    cmd.delete(&QuerySet::<Card>::new(Filter::all()), retired, None)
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
    assert_ne!(display, thumbnail);
    let mut client = login(&app, "artist", password).await?;
    let early = order(&app, &mut client, "Snow", b"press\x00A").await?;
    assert!(app.tasks().run_one().await?);
    let late = order(&app, &mut client, "Rain", b"press\x00B").await?;
    app.close().await;
    let before = Before {
        store: digest(&fs::read(MARKER)?),
        early,
        late,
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

async fn advanced(url: &str, before: &Before, password: &str, upgrade: bool) -> Result<()> {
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
    // The earlier model cannot open the irreversibly changed source.
    assert!(matches!(
        previous(url)?.start().await,
        Err(Error::Schema(_))
    ));
    let after = status(&project).await?;
    assert!(after.starts_with(&before.status) && after != before.status);
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let card = tx.one(&QuerySet::<NewCard>::new(Filter::all())).await?;
    assert_eq!(card.id.get(), before.card.get());
    assert_eq!(card.owner.id(), before.owner);
    assert_eq!(card.photo.id(), before.photo);
    assert_eq!(card.edition, "초판");
    tx.rollback().await?;
    if upgrade {
        reconcile(&app, before, false).await?;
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
    check_receipts(before)?;
    assert_eq!(app.tasks().get(&before.late.task).await?.state, State::Done);
    let mut editor = login(&app, "editor", password).await?;
    let files = format!("/api/proofs/{}/files/", before.late.proof);
    if upgrade {
        editor
            .upload_files(
                &files,
                3,
                &[
                    ("master", "next.bin", b"changed"),
                    ("preview", "next.txt", b"revised preview"),
                ],
            )
            .await?
            .expect_status(200);
    }
    editor
        .get(&before.late.master.url)
        .await?
        .expect_status(404);
    editor
        .get(&before.late.preview.url)
        .await?
        .expect_status(404);
    let latest = editor.get(&files).await?.expect_status(200).json()?;
    assert_eq!(latest["version"], 4);
    let master = file_url(&latest, "master");
    let mut guest = app.client();
    guest.get(master).await?.expect_status(404);
    assert_eq!(
        editor.get(master).await?.expect_status(200).bytes(),
        b"changed"
    );
    assert_eq!(
        guest
            .get(file_url(&latest, "preview"))
            .await?
            .expect_status(200)
            .bytes(),
        b"revised preview"
    );
    for (thumb, size) in [(false, (4, 2)), (true, (2, 1))] {
        let cmd = app.command(before.owner).await?;
        assert!(!cmd.actor().can("gallery.print"));
        let (image, _) = cmd.image(before.photo, thumb).await?;
        let pixels = image::load_from_memory(&image).unwrap().to_rgba8();
        assert_eq!(pixels.dimensions(), size);
        assert_eq!(pixels[(0, 0)][0], 200);
    }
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
    auth.revoke_all(auth.find_user("editor").await?.id).await?;
    let cmd = app.command(before.owner).await?;
    assert!(!cmd.actor().can("gallery.print"));
    let (thumb, _) = cmd.image(before.photo, true).await?;
    assert_eq!(digest(&thumb), before.thumbnail);
    let path = format!("/cards/{}/", before.card);
    let thumb = format!("{path}?thumbnail=true");
    let mut guest = app.client();
    let mut visitor = login(app, "visitor", password).await?;
    let mut artist = login(app, "artist", password).await?;
    let mut editor = login(app, "editor", password).await?;
    for (address, hash) in [(&path, &before.display), (&thumb, &before.thumbnail)] {
        guest.get(address).await?.expect_status(401);
        visitor.get(address).await?.expect_status(403);
        let response = artist.get(address).await?.expect_status(200);
        assert_eq!(&digest(response.bytes()), hash);
    }
    for order in [&before.early, &before.late] {
        let path = format!("/api/proofs/{}/files/", order.proof);
        let list = guest.get(&path).await?.expect_status(200).json()?;
        assert_eq!(list["files"].as_array().unwrap().len(), 1);
        assert_eq!(file_url(&list, "preview"), order.preview.url);
        order.preview.check(&mut guest).await?;
        for reader in [&mut guest, &mut visitor, &mut artist] {
            reader.get(&order.master.url).await?.expect_status(404);
        }
        let private = editor.get(&path).await?.expect_status(200).json()?;
        assert_eq!(private["files"].as_array().unwrap().len(), 2);
        assert_eq!(file_url(&private, "master"), order.master.url);
        order.master.check(&mut editor).await?;
        let audit = app.audit_key("gallery.proofs", order.proof).await?;
        assert_eq!(audit.len(), 3);
        assert_eq!(audit[1].action, "files.set");
        assert_eq!(audit[2].version, Some(3));
        assert_eq!(audit[2].actor_id, before.owner.to_string());
        assert_eq!(audit[2].request_id, order.request);
    }
    Ok(())
}

async fn restored(url: &str, before: &Before, password: &str) -> Result<()> {
    let project = previous(url)?;
    assert_eq!(status(&project).await?, before.status);
    assert_eq!(digest(&fs::read(MARKER)?), before.store);
    // A database-only restore with another store must fail before serving.
    fs::rename(".local/files", ".local/recovered")?;
    assert!(matches!(project.start().await, Err(Error::Schema(_))));
    fs::rename(".local/files", ".local/unrelated")?;
    fs::rename(".local/recovered", ".local/files")?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let card = tx.one(&QuerySet::<Card>::new(Filter::all())).await?;
    let photos = QuerySet::<Photo>::new(Filter::all());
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
    reconcile(&app, before, true).await?;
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
        "upgrade" => advanced(&url, &before, &password, true).await,
        "check-source" => advanced(&url, &before, &password, false).await,
        "check-restore" => restored(&url, &before, &password).await,
        _ => Err(OPT_IN),
    }
}
