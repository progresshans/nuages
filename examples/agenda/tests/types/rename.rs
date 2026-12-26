//! Import an existing standalone event list into the current Agenda app.
use nuages::prelude::*;
use serde_json::{Value, json};
use std::{fs, process::Command};

#[derive(Model)]
#[model(name = "agenda.Event", table = "agenda_event")]
struct EarlierEvent {
    id: Key<Self>,
    #[column(max_len = 120)]
    title: String,
    #[column(max_len = 48)]
    track: String,
    #[column(max_len = 100)]
    hall: String,
    #[column(min = 0)]
    seats: Option<i64>,
    note: Option<String>,
    visible: Option<bool>,
    version: Revision,
}

#[tokio::test]
async fn agenda_cli_renames_existing_event_fields_before_opening_the_public_guide() -> Result<()> {
    let root = tempfile::tempdir()?;
    let previous = App::new("Earlier events")
        .model::<EarlierEvent>()
        .project(root.path())?;
    let file = previous.migrations().make()?.unwrap();
    let original = fs::read(&file)?;
    previous.migration_command("apply").await?;
    let app = previous.start().await?;
    let mut tx = app.transaction().await?;
    for (title, visible) in [
        ("Concert", Some(true)),
        ("Draft", None),
        ("Cancelled", Some(false)),
    ] {
        tx.insert::<EarlierEvent>(vec![
            EarlierEvent::TITLE.set(title.to_owned()),
            EarlierEvent::TRACK.set("jazz".to_owned()),
            EarlierEvent::HALL.set("Seoul".to_owned()),
            EarlierEvent::VISIBLE.set(visible),
        ])
        .await?;
    }
    tx.commit().await?;
    app.close().await;

    let make = |options: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_agenda"))
            .current_dir(root.path())
            .env("DATABASE_URL", "")
            .env_remove("AGENDA_CURSOR_KEY")
            .env_remove("AGENDA_LOCAL_SMTP_PORT")
            .args(["migrations", "make"])
            .args(options)
            .output()
    };
    for bad in [
        &[][..],
        &["--rename", "Event", "hall", "room"],
        &["--rename", "agenda.Event", "visible", "--dry-run"],
        &["--dry-run", "--dry-run"],
    ] {
        assert!(!make(bad)?.status.success());
    }
    let mut options = vec![
        "--rename",
        "agenda.Event",
        "visible",
        "approved",
        "--rename",
        "agenda.Event",
        "hall",
        "room",
        "--dry-run",
    ];
    let preview = make(&options)?;
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let diff: Value = serde_json::from_slice(&preview.stdout)?;
    let renames: Vec<_> = diff["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|op| op["op"] == "rename_column")
        .collect();
    assert_eq!(renames.len(), 2);
    assert_eq!(renames[0]["from"], "hall");
    assert_eq!(renames[0]["to"], "room");
    assert_eq!(renames[1]["from"], "visible");
    assert_eq!(renames[1]["to"], "approved");
    assert_eq!(fs::read_dir(file.parent().unwrap())?.count(), 1);
    options.pop();
    let written = make(&options)?;
    assert!(
        written.status.success(),
        "{}",
        String::from_utf8_lossy(&written.stderr)
    );
    assert_eq!(fs::read(&file)?, original);
    assert_eq!(fs::read_dir(file.parent().unwrap())?.count(), 2);
    // The same --rename is stale after writing. A plain preview and make
    // should now both be no-ops and preserve the exact file inspected.
    let second = file.with_file_name("000002.json");
    let saved = fs::read(&second)?;
    let entry: Value = serde_json::from_slice(&saved)?;
    assert_eq!(entry["id"], diff["id"]);
    assert_eq!(entry["version"], diff["version"]);
    let transform = entry["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["op"] == "transform" && op["model"] == "agenda.Event")
        .unwrap();
    let edits = transform["edits"].as_array().unwrap();
    assert_eq!(edits.len(), renames.len());
    for (actual, planned) in edits.iter().zip(renames) {
        assert_eq!(actual["from"], planned["from"]);
        assert_eq!(actual["to"], planned["to"]);
    }
    assert!(!make(&options)?.status.success());
    let empty = make(&["--dry-run"])?;
    assert!(empty.status.success() && serde_json::from_slice::<Value>(&empty.stdout)?.is_null());
    assert!(make(&[])?.status.success());
    assert_eq!(fs::read(second)?, saved);
    assert_eq!(fs::read_dir(file.parent().unwrap())?.count(), 2);

    #[cfg(feature = "delivery")]
    let current = agenda::app_with_mailer(nuages::mail::Mailer::local());
    #[cfg(not(feature = "delivery"))]
    let current = agenda::app();
    let project = current.project(root.path())?;
    project.migrations().check_history()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let guide = app
        .client()
        .get("/api/guide/jazz/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        guide["items"],
        json!([{"id":"1","title":"Concert","room":"Seoul","seats":null}])
    );
    let operator = app.test_user("operator").await?;
    app.auth()?
        .provision_staff(operator.id(), "team", "agenda.manage")
        .await?;
    let mut staff = operator.login().await?;
    for (id, approved) in [("1", Some(true)), ("2", None), ("3", Some(false))] {
        let item = staff
            .get(&format!("/api/events/{id}/"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(item.get("approved"), Some(&json!(approved)));
        assert_eq!(item["room"], "Seoul");
        assert_eq!(item["version"], 1);
    }
    app.close().await;
    Ok(())
}
