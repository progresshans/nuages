//! Exercise actual Agenda routes, file storage and the committed worker queue.
//! Only the explicitly ignored SMTP case connects to a capture server.
#![cfg(all(feature = "delivery", feature = "sqlite"))]

#[path = "delivery/upgrade.rs"]
mod upgrade;

use agenda::Reservation;
use nuages::{
    Client, Project,
    mail::{DeliveryError, Mail, Mailer},
    prelude::*,
    tasks::{Resolution, State, TaskInput},
};
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

const RECIPIENT: &str = "confirmation-editor@example.test";
const ARRIVAL: &[u8] = b"Collect your ticket at desk B.";
const MAP: &[u8] = b"Use the east entrance.";

struct Site {
    app: Application,
    project: Project,
    author: Client,
    editor: Client,
    editor_id: i64,
    event: String,
    password: String,
    root: tempfile::TempDir,
}

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name, "password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn site(mailer: Mailer) -> Result<Site> {
    setup(agenda::app_with_mailer(mailer)).await
}

async fn setup(definition: App) -> Result<Site> {
    let root = tempfile::tempdir()?;
    let project = definition.connections(1).project(root.path())?;
    project.migration_command("make").await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let auth = app.auth()?;
    for (name, address) in [("author", "author@example.test"), ("confirmer", RECIPIENT)] {
        let actor = auth.create_user(name, &password).await?;
        auth.provision_staff(actor.id, "organizers", "agenda.manage")
            .await?;
        auth.set_verified_email(actor.id, address).await?;
    }
    let editor_id = auth.find_user("confirmer").await?.id;
    let mut author = login(&app, "author", &password).await?;
    let editor = login(&app, "confirmer", &password).await?;
    let event = author
        .post_json(
            "/api/events/",
            json!({
                "title":"Jazz night", "track":"jazz", "room":"Hall A", "approved":false,
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    Ok(Site {
        app,
        project,
        author,
        editor,
        editor_id,
        event: event["id"].as_str().unwrap().into(),
        password,
        root,
    })
}

fn url<'a>(listed: &'a Value, name: &str) -> &'a str {
    listed["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == name)
        .unwrap()["url"]
        .as_str()
        .unwrap()
}

#[tokio::test]
async fn event_visibility_and_document_slot_both_limit_downloads() -> Result<()> {
    let mut site = site(Mailer::local()).await?;
    let mut guest = site.app.client();
    site.app
        .auth()?
        .create_user("viewer", &site.password)
        .await?;
    agenda::grant_viewer(&site.app, "viewer").await?;
    let mut viewer = login(&site.app, "viewer", &site.password).await?;
    let detail = format!("/api/events/{}/", site.event);
    let files = format!("{detail}files/");
    // Exceed Agenda's spill threshold while staying inside this slot's
    // configured upload size. The mixed request also has private documents.
    let poster = b"Jazz night - Hall A\n".repeat(6401);
    let saved = site
        .author
        .upload_files(
            &files,
            1,
            &[
                ("applications", "request-a.txt", b"private A"),
                ("applications", "request-b.txt", b"private B"),
                ("poster", "poster.txt", poster.as_slice()),
            ],
        )
        .await?
        .expect_status(200)
        .json()?;
    let public = url(&saved, "poster.txt");
    let private = url(&saved, "request-a.txt");
    assert_eq!(saved["version"], 2);
    let poster_id = saved["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["slot"] == "poster")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let reference = AttachmentRef {
        resource: "agenda.events",
        owner: &site.event,
        version: 2,
        slot: agenda::Event::POSTER.name(),
        organization: None,
    };
    let mut source = site
        .app
        .attachment_stream_for(site.editor_id, reference, poster_id)
        .await?;
    let mut length = 0;
    let mut parts = 0;
    while let Some(chunk) = source.next_chunk().await? {
        assert_eq!(chunk, poster[length..length + chunk.len()]);
        length += chunk.len();
        parts += 1;
    }
    assert_eq!(length, poster.len());
    assert!(parts > 1);
    assert_eq!(
        site.editor.get(private).await?.expect_status(200).bytes(),
        b"private A"
    );
    guest.get(public).await?.expect_status(404);
    viewer.get(&detail).await?.expect_status(200);
    viewer.get(private).await?.expect_status(404);
    viewer.get(public).await?.expect_status(404);
    site.author
        .patch_json(&detail, json!({"version":2, "approved":true}))
        .await?
        .expect_status(200);
    assert!(matches!(
        site.app
            .attachment_stream_for(site.editor_id, reference, poster_id)
            .await,
        Err(Error::StaleVersion)
    ));
    for user in [&mut viewer, &mut guest] {
        let visible = user.get(&files).await?.expect_status(200).json()?;
        assert_eq!(visible["files"].as_array().unwrap().len(), 1);
        assert_eq!(url(&visible, "poster.txt"), public);
        assert_eq!(
            user.get(public).await?.expect_status(200).bytes(),
            poster.as_slice()
        );
        user.get(private).await?.expect_status(404);
    }
    #[cfg(feature = "html")]
    {
        let page = guest
            .get(&format!("/events/{}/", site.event))
            .await?
            .expect_status(200);
        let display = page.text()?;
        assert!(display.contains("poster.txt") && !display.contains("request-a.txt"));
        assert!(display.contains(&format!("{} B", poster.len())));
        assert!(!display.contains("512 KiB"));
        let editor = site
            .author
            .get(&format!("/events/{}/", site.event))
            .await?
            .expect_status(200);
        let display = editor.text()?;
        assert!(display.contains("512 KiB") && display.contains("256 KiB"));
        assert!(display.contains("request-a.txt"));
        let staff = format!("/admin/events/{}/", site.event);
        let staff_upload = format!("{staff}files/");
        let edit = site
            .editor
            .get(&format!("{staff}change/"))
            .await?
            .expect_status(200);
        let html = edit.text()?.replace("&#x2f;", "/");
        assert!(html.contains(&staff_upload) && html.contains("request-a.txt"));
        let report = viewer.get(&staff).await?.expect_status(200);
        let html = report.text()?.replace("&#x2f;", "/");
        assert!(html.contains("poster.txt") && !html.contains("request-a.txt"));
        assert!(!html.contains("multipart/form-data"));
    }
    let next = [("poster", "revised.txt", b"Updated time".as_slice())];
    site.author
        .upload_files(&files, 2, &next)
        .await?
        .expect_status(409);
    guest.get(public).await?.expect_status(200);
    let saved = site
        .author
        .upload_files(&files, 3, &next)
        .await?
        .expect_status(200)
        .json()?;
    guest.get(public).await?.expect_status(404);
    site.author.get(private).await?.expect_status(200);
    let updated = url(&saved, "revised.txt");
    guest.get(updated).await?.expect_status(200);
    site.author
        .patch_json(&detail, json!({"version":4, "approved":false}))
        .await?
        .expect_status(200);
    guest.get(updated).await?.expect_status(404);
    site.app.close().await;
    Ok(())
}

async fn reserve(site: &mut Site, desk: Option<&str>) -> Result<UuidKey<Reservation>> {
    let performance = site
        .author
        .post_json(
            "/api/performances/",
            json!({
                "event":site.event, "day":"2027-01-02", "doors_at":"15:00",
            }),
        )
        .await?
        .expect_status(201)
        .json()?;
    let mut input = json!({
        "performance":performance["id"], "seat":"B-17", "pickup_day":"2027-01-02",
        "pickup_at":"14:45", "booked_at":"2027-01-01T21:05:15+09:00",
        "price_usd":"42.50", "preferences":{"value":{"email":"preferences@example.test"}}
    });
    if let Some(desk) = desk {
        input["pickup_desk"] = desk.into();
    }
    let row = site
        .author
        .post_json("/api/reservations/", input)
        .await?
        .expect_status(201)
        .json()?;
    let id: UuidKey<Reservation> = row["id"].as_str().unwrap().parse()?;
    Ok(id)
}

async fn booking(site: &mut Site) -> Result<UuidKey<Reservation>> {
    let id = reserve(site, Some("  동문\u{2028}B  ")).await?;
    site.author
        .post_json(
            "/api/tickets/",
            json!({"reservation":id, "holder":"holder@example.test"}),
        )
        .await?
        .expect_status(201);
    let path = format!("/api/reservations/{id}/files/");
    site.author
        .upload_files(&path, 1, &[("instructions", "disguised.txt", &[0xff, 0])])
        .await?
        .expect_status(415);
    attach(site, id).await?;
    Ok(id)
}

async fn attach(site: &mut Site, id: UuidKey<Reservation>) -> Result<()> {
    let path = format!("/api/reservations/{id}/files/");
    let saved = site
        .author
        .upload_files(
            &path,
            1,
            &[
                ("instructions", "arrival.txt", ARRIVAL),
                ("records", "staff-only.txt", b"internal record"),
                ("instructions", "map.txt", MAP),
            ],
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(saved["version"], 2);
    site.app
        .client()
        .get(url(&saved, "arrival.txt"))
        .await?
        .expect_status(404);
    Ok(())
}

async fn rollback(site: &mut Site, id: UuidKey<Reservation>) -> Result<()> {
    // Reject the entire replacement, preserving the instructions that
    // should eventually reach the confirming editor.
    let path = format!("/api/reservations/{id}/");
    let files = format!("{path}files/");
    let before = site.author.get(&files).await?.expect_status(200).json()?;
    site.author
        .upload_files(
            &files,
            2,
            &[
                ("records", "replacement.txt", b"new internal notes"),
                ("instructions", "blank.txt", b"   "),
            ],
        )
        .await?
        .expect_status(415);
    assert_eq!(
        site.author.get(&files).await?.expect_status(200).json()?,
        before
    );

    // Fail the final queue-history insert after the action, mandatory audit,
    // local notice and task itself have all been written on this connection.
    let options = SqliteConnectOptions::new().filename(site.project.database_path().unwrap());
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    sqlx::query(
        "CREATE TRIGGER fail_task BEFORE INSERT ON nuages_task_history
         BEGIN SELECT RAISE(ABORT, 'queue unavailable'); END",
    )
    .execute(&db)
    .await?;
    site.editor
        .post_json(&format!("{path}confirm/"), json!({"version":2}))
        .await?
        .expect_status(500);
    sqlx::query("DROP TRIGGER fail_task").execute(&db).await?;
    db.close().await;
    let current = site.author.get(&path).await?.expect_status(200).json()?;
    assert_eq!(current["version"], 2);
    assert_eq!(current["confirmed"], false);
    assert_eq!(
        site.app.audit_key("agenda.reservations", id).await?.len(),
        2
    );
    assert!(!site.app.jobs().unwrap().deliver_one().await?);
    assert!(site.app.tasks().list().await?.is_empty());
    assert!(!site.app.tasks().run_one().await?);
    Ok(())
}

async fn confirm(site: &mut Site, id: UuidKey<Reservation>) -> Result<String> {
    let path = format!("/api/reservations/{id}/");
    let action = format!("{path}confirm/");
    site.editor
        .post_json(&action, json!({"version":2}))
        .await?
        .expect_status(200);
    site.editor
        .post_json(&action, json!({"version":2}))
        .await?
        .expect_status(403);
    site.author
        .upload_files(
            &format!("{path}files/"),
            3,
            &[("instructions", "late.txt", b"late")],
        )
        .await?
        .expect_status(403);
    let audit = site.app.audit_key("agenda.reservations", id).await?;
    assert_eq!(audit.len(), 3);
    assert_eq!(audit[2].actor_id, site.editor_id.to_string());
    assert_eq!(audit[2].action, "agenda.confirm");
    let tasks = site.app.tasks().list().await?;
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(task.state, State::Queued);
    assert_eq!(task.request_id.as_ref(), Some(&audit[2].request_id));
    assert!(
        matches!(&task.input, TaskInput::Resource { object, revision:3, .. } if *object == id.object_id())
    );
    Ok(task.id.clone())
}

fn check_mail(mail: Mail, id: UuidKey<Reservation>, task_id: &str, recipient: &str) {
    assert_eq!(mail.to(), recipient);
    assert_eq!(mail.id(), Some(task_id));
    assert_eq!(mail.subject(), "Agenda 예약 확정 안내");
    let number = id.to_string();
    for value in [number.as_str(), "B-17", "2027-01-02", "14:45"] {
        assert!(mail.text().contains(value));
    }
    assert!(!mail.text().contains("@example.test"));
    assert_eq!(mail.attachments().len(), 2);
    for (name, content) in [("arrival.txt", ARRIVAL), ("map.txt", MAP)] {
        let attachment = mail
            .attachments()
            .iter()
            .find(|a| a.filename() == name)
            .unwrap();
        assert_eq!(attachment.content_type(), "text/plain");
        assert_eq!(attachment.bytes(), content);
    }
}

#[tokio::test]
async fn rollback_restart_and_concurrent_consumers_keep_one_confirmation() -> Result<()> {
    let mailer = Mailer::local();
    let mut site = site(mailer.clone()).await?;
    let id = booking(&mut site).await?;
    rollback(&mut site, id).await?;
    let receipt = confirm(&mut site, id).await?;
    assert!(mailer.take().is_none());
    site.app.close().await;
    let app = site.project.start().await?;
    let peer = site.project.start().await?;
    let (a, b) = (app.tasks(), peer.tasks());
    let (first, second) = tokio::join!(a.run_one(), b.run_one());
    assert_ne!(first?, second?);
    assert_eq!(a.get(&receipt).await?.state, State::Done);
    assert!(!a.run_one().await?);
    let message = mailer.take().unwrap();
    assert!(
        message
            .text()
            .lines()
            .any(|line| line == "수령 창구 동문 B")
    );
    check_mail(message, id, &receipt, RECIPIENT);
    assert!(mailer.take().is_none());
    let notices = app.jobs().unwrap();
    assert!(notices.deliver_one().await?);
    assert!(!notices.deliver_one().await?);
    assert_eq!(notices.notifications().await?.len(), 1);
    assert_eq!(app.audit_key("agenda.reservations", id).await?.len(), 3);
    peer.close().await;
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn revoked_editor_and_unverified_inbox_stop_before_submission() -> Result<()> {
    let mailer = Mailer::local();
    let mut site = site(mailer.clone()).await?;
    let id = booking(&mut site).await?;
    let receipt = confirm(&mut site, id).await?;
    let tasks = site.app.tasks();
    let auth = site.app.auth()?;
    auth.set_staff(site.editor_id, false).await?;
    assert!(tasks.run_one().await?);
    let blocked = tasks.get(&receipt).await?;
    assert_eq!(blocked.state, State::Stopped);
    assert!(mailer.take().is_none());
    auth.set_staff(site.editor_id, true).await?;
    auth.set_membership(site.editor_id, "organizers", false)
        .await?;
    tasks.replay(&blocked).await?;
    assert!(tasks.run_one().await?);
    let blocked = tasks.get(&receipt).await?;
    assert_eq!(blocked.state, State::Stopped);
    assert!(mailer.take().is_none());
    auth.set_membership(site.editor_id, "organizers", true)
        .await?;
    auth.clear_verified_email(site.editor_id).await?;
    tasks.replay(&blocked).await?;
    assert!(tasks.run_one().await?);
    let blocked = tasks.get(&receipt).await?;
    assert_eq!(blocked.state, State::Stopped);
    assert!(mailer.take().is_none());
    let current = "new-editor@example.test";
    auth.set_verified_email(site.editor_id, current).await?;
    tasks.replay(&blocked).await?;
    assert!(tasks.run_one().await?);
    check_mail(mailer.take().unwrap(), id, &receipt, current);
    assert!(mailer.take().is_none());
    site.app.close().await;
    Ok(())
}

// Sample the same database from a separate operator process. Its own
// in-process server counters would say nothing about the live application.
fn backlog(site: &Site) -> Result<Value> {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agenda"))
        .current_dir(site.root.path())
        .env_remove("DATABASE_URL")
        .env_remove("NUAGES_ORIGIN")
        .env_remove("AGENDA_CURSOR_KEY")
        .env_remove("AGENDA_LOCAL_SMTP_PORT")
        .args(["tasks", "backlog"])
        .output()?;
    assert!(output.status.success());
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[tokio::test]
async fn lost_provider_response_requires_receipt_reconciliation() -> Result<()> {
    let capture = Mailer::local();
    let accepted = capture.clone();
    let provider = Mailer::provider(move |mail| {
        let accepted = accepted.clone();
        async move {
            accepted.send(mail).await?;
            Err(DeliveryError::Unknown)
        }
    });
    let mut site = site(provider).await?;
    let id = booking(&mut site).await?;
    let receipt = confirm(&mut site, id).await?;
    let pending = backlog(&site)?;
    assert_eq!(pending["due"], 1);
    assert!(pending["oldest_due_secs"].is_u64());
    let tasks = site.app.tasks();
    assert!(tasks.run_one().await?);
    let unknown = tasks.get(&receipt).await?;
    assert_eq!(unknown.state, State::Unknown);
    let report = backlog(&site)?;
    assert_eq!(report["unknown"], 1);
    assert_eq!(report["due"], 0);
    assert!(report["oldest_due_secs"].is_null());
    let output = report.to_string();
    for private in [&receipt[..], RECIPIENT, "agenda.confirmation"] {
        assert!(!output.contains(private));
    }
    assert!(tasks.replay(&unknown).await.is_err());
    assert!(!tasks.run_one().await?);
    check_mail(capture.take().unwrap(), id, &receipt, RECIPIENT);
    tasks.resolve(&unknown, Resolution::Delivered).await?;
    assert_eq!(backlog(&site)?["unknown"], 0);
    assert_eq!(tasks.get(&receipt).await?.state, State::Done);
    assert!(!tasks.run_one().await?);
    assert!(capture.take().is_none());
    site.app.close().await;
    Ok(())
}

#[cfg(feature = "smtp")]
#[tokio::test]
#[ignore = "requires an isolated capture-only SMTP server on NUAGES_TEST_SMTP_PORT"]
async fn isolated_smtp_confirmation() -> Result<()> {
    use nuages::mail::Smtp;
    let port = std::env::var("NUAGES_TEST_SMTP_PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or(Error::Invalid("missing test SMTP port"))?;
    let mailer = Mailer::smtp("agenda@example.test", Smtp::local(port))?
        .timeout(std::time::Duration::from_secs(10))?;
    let mut site = site(mailer).await?;
    let id = booking(&mut site).await?;
    let receipt = confirm(&mut site, id).await?;
    let tasks = site.app.tasks();
    assert!(tasks.run_one().await?);
    assert_eq!(tasks.get(&receipt).await?.state, State::Done);
    assert!(!tasks.run_one().await?);
    println!("Accepted confirmation for task {receipt}");
    site.app.close().await;
    Ok(())
}
