//! Interactions between generated forms, the admin, a public guide and its API.
//! Requests use the app's router, with a private SQLite file by default.
#![cfg(feature = "sqlite")]

#[path = "../../../crates/nuages/tests/support/isolated.rs"]
mod isolated;
#[path = "types/load.rs"]
mod load;
#[path = "types/portable.rs"]
mod portable;

use nuages::{Client, Result, TestApp};
#[cfg(feature = "html")]
use serde_json::Value;
use serde_json::json;

async fn fixture() -> Result<(TestApp, Client)> {
    let app = agenda::app().test().await?;
    let staff = app.test_user("organizer").await?;
    app.auth()?
        .provision_staff(staff.id(), "organizers", "agenda.manage")
        .await?;
    let client = staff.login().await?;
    Ok((app, client))
}

#[cfg(feature = "html")]
async fn record(c: &mut Client) -> Result<Value> {
    c.get("/api/events/1/").await?.expect_status(200).json()
}
#[cfg(feature = "html")]
fn edit<'a>(title: &'a str, version: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("title", title),
        ("version", version),
        ("room", "A"),
        ("track", "jazz"),
    ]
}

#[cfg(feature = "html")]
#[tokio::test]
async fn form_admin_and_json_keep_empty_null_zero_and_false_distinct() -> Result<()> {
    let (app, mut c) = fixture().await?;
    let form = c.get("/events/new/").await?.expect_status(200);
    for name in ["approved", "note:blank"] {
        assert!(form.text()?.contains(&format!("name=\"{name}\"")));
    }
    c.post_form(
        "/events/new/",
        &[
            ("title", "First"),
            ("room", "A"),
            ("track", "jazz"),
            ("seats", ""),
            ("note", ""),
            ("note:blank", "null"),
            ("approved", ""),
        ],
    )
    .await?
    .expect_status(303);
    let first = record(&mut c).await?;
    assert_eq!(
        first,
        json!({"id":"1","title":"First","room":"A","track":"jazz",
        "seats":null,"note":null,"approved":null,"version":1})
    );

    let url = "/events/1/edit/";
    let admin = "/admin/events/1/change/";
    // Also accept an old form without the new controls.
    let mut fields = edit("Renamed", "1");
    fields.extend([("seats", ""), ("note", "")]);
    c.post_form(url, &fields).await?.expect_status(303);
    let mut expected = first;
    expected["title"] = "Renamed".into();
    expected["version"] = 2.into();
    assert_eq!(record(&mut c).await?, expected);

    let mut fields = edit("Renamed", "2");
    fields.extend([
        ("seats", "0"),
        ("approved", "0"),
        ("note", ""),
        ("note:blank", "empty"),
    ]);
    c.post_form(admin, &fields).await?.expect_status(303);
    let state = record(&mut c).await?;
    assert_eq!(state["seats"], "0");
    assert_eq!(state["note"], "");
    assert_eq!(state["approved"], false);
    assert_eq!(state["version"], 3);

    // JSON omission preserves the other fields. A stale form cannot undo the change.
    c.patch_json("/api/events/1/", json!({"version":3,"note":"private"}))
        .await?
        .expect_status(200);
    c.post_form(url, &fields).await?.expect_status(409);
    let before = record(&mut c).await?;
    assert_eq!(before["approved"], false);
    assert_eq!(before["seats"], "0");
    assert_eq!(before["note"], "private");
    let mut fields = edit("Changed", "4");
    fields.extend([
        ("seats", "-2"),
        ("approved", "1"),
        ("note", ""),
        ("note:blank", "empty"),
    ]);
    let invalid = c.post_form(admin, &fields).await?.expect_status(422);
    assert!(invalid.text()?.contains("data-code=\"too_small\""));
    assert!(invalid.text()?.contains("value=\"empty\" selected"));
    assert_eq!(record(&mut c).await?, before);

    let mut fields = edit("Changed", "4");
    fields.extend([
        ("seats", "50"),
        ("approved", "1"),
        ("note", ""),
        ("note:blank", "null"),
    ]);
    c.post_form(url, &fields).await?.expect_status(303);
    let row = record(&mut c).await?;
    assert_eq!(row["seats"], "50");
    assert_eq!(row["approved"], true);
    assert!(row["note"].is_null());
    let mut fields = edit("Changed", "5");
    fields.extend([
        ("seats", ""),
        ("approved", ""),
        ("note", "memo"),
        ("note:blank", "null"),
    ]);
    c.post_form(admin, &fields).await?.expect_status(303);
    let row = record(&mut c).await?;
    assert!(row["seats"].is_null() && row["approved"].is_null());
    assert_eq!(row["note"], "memo");
    c.patch_json(
        "/api/events/1/",
        json!({"version":6,"note":null,"approved":false}),
    )
    .await?
    .expect_status(200);
    let row = record(&mut c).await?;
    assert_eq!(row["approved"], false);
    assert!(row["note"].is_null());
    let audit = app.audit("agenda.events", 1).await?;
    assert_eq!(audit.len(), 7);
    assert_eq!(audit[1].fields, ["title"]);
    assert_eq!(audit[2].fields, ["seats", "note", "approved"]);
    assert_eq!(audit[3].fields, ["note"]);
    app.close().await
}

#[cfg(feature = "html")]
#[tokio::test]
async fn blank_choice_is_scoped_to_a_present_editable_text_field() -> Result<()> {
    let (app, mut c) = fixture().await?;
    c.post_json(
        "/api/events/",
        json!({"title":"Morning","room":"A","track":"jazz","note":null}),
    )
    .await?
    .expect_status(201);
    let url = "/events/1/edit/";
    // The legacy form with an empty text control must not change a JSON null.
    let mut fields = edit("Noon", "1");
    fields.extend([("note", ""), ("seats", "50")]);
    c.post_form(url, &fields).await?.expect_status(303);
    let state = record(&mut c).await?;
    assert!(state["note"].is_null());
    assert!(state["approved"].is_null());
    for extra in [
        [("title:blank", "null"), ("note", "")],
        [("note:blank", "null"), ("seats", "1")],
    ] {
        let mut fields = edit("Rejected", "2");
        fields.extend(extra);
        c.post_form(url, &fields).await?.expect_status(403);
    }
    let mut fields = edit("Rejected", "2");
    fields.extend([("note", ""), ("note:blank", "unexpected")]);
    let response = c.post_form(url, &fields).await?.expect_status(422);
    assert!(response.text()?.contains("href=\"#field-note-blank\""));
    c.patch_json(
        "/api/events/1/",
        json!({"version":2,"note":"","note:blank":"null"}),
    )
    .await?
    .expect_status(403);
    c.patch_json("/api/events/1/", json!({"version":2,"seats":""}))
        .await?
        .expect_status(422);
    assert_eq!(record(&mut c).await?, state);
    assert_eq!(app.audit("agenda.events", 1).await?.len(), 2);
    app.close().await
}

#[tokio::test]
async fn guide_and_api_only_serve_the_approved_projection() -> Result<()> {
    let (app, mut c) = fixture().await?;
    let mut guest = app.client();
    for (title, track, approved) in [
        ("live & <blue>", "jazz", Some(true)),
        ("live pending", "jazz", None),
        ("live rejected", "jazz", Some(false)),
        ("live folk", "folk", Some(true)),
        ("recording", "jazz", Some(true)),
    ] {
        c.post_json(
            "/api/events/",
            json!({
                "title":title,"track":track,"room":"A","approved":approved,"note":"staff only",
                "seats":(title == "recording").then_some("9007199254740993")
            }),
        )
        .await?
        .expect_status(201);
    }
    let api = "/api/guide/jazz/?q=live";
    let list = guest.get(api).await?.expect_status(200).json()?;
    assert_eq!(
        list["items"],
        json!([{"title":"live & <blue>","id":"1","room":"A","seats":null}])
    );
    assert_eq!(c.get(api).await?.json()?, list);
    // A typed guide must preserve values a JavaScript number would round.
    let recording = guest
        .get("/api/guide/jazz/?q=recording")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        recording["items"],
        json!([{
            "title":"recording", "id":"5", "room":"A", "seats":"9007199254740993"
        }])
    );
    assert_eq!(c.get("/api/events/2/").await?.status(), 200);
    // The assignment rule is attached to the resource, even without an
    // installed admin screen. A declined and an unknown event look alike.
    for event in ["3", "9999999"] {
        let denied = c
            .post_json(
                "/api/presentations/",
                json!({"event":event,"title":"Closed","speaker":"Kim"}),
            )
            .await?
            .expect_status(422)
            .json()?;
        assert_eq!(denied["errors"][0]["path"], json!(["event"]));
    }
    assert_eq!(
        c.get("/api/presentations/").await?.json()?["items"],
        json!([])
    );
    guest.get("/api/events/2/").await?.expect_status(404);
    guest
        .get("/api/guide/jazz/?q=one&q=two")
        .await?
        .expect_status(400);
    guest
        .get("/api/guide/jazz/?unknown=something")
        .await?
        .expect_status(400);
    guest.get("/api/guide/jazz.trio/").await?.expect_status(404);
    let spec = guest
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    assert!(spec["paths"].get("/guide/{slug}/").is_none());
    assert!(spec["paths"].get("/api/program/").is_none());
    // The default app has no directory key and still serves talk creation.
    let talks = &spec["paths"]["/api/events/{event}/talks/"];
    assert!(talks.get("get").is_none() && talks["post"].is_object());
    guest.get("/api/program/1/").await?.expect_status(404);
    let operation = &spec["paths"]["/api/guide/{slug}/"]["get"];
    assert_eq!(operation["security"], json!([{},{"session":[]}]));
    let schema = &operation["responses"]["200"]["content"]["application/json"]["schema"];
    let props = schema["properties"]["items"]["items"]["properties"]
        .as_object()
        .unwrap();
    assert_eq!(props["seats"]["type"], json!(["string", "null"]));
    assert_eq!(props["seats"]["format"], "int64-decimal");
    assert!(!props.contains_key("note") && !props.contains_key("approved"));
    #[cfg(feature = "html")]
    {
        let guide = guest.get("/guide/jazz/?q=live").await?.expect_status(200);
        let text = guide.text()?;
        assert!(text.contains("live &amp; &lt;blue&gt;"));
        assert!(
            text.contains("/api/guide/jazz/?q=live&amp;page=1")
                || text.contains("q=live&amp;page=1")
        );
        for hidden in [
            "staff only",
            "pending",
            "rejected",
            "live folk",
            "recording",
        ] {
            assert!(!text.contains(hidden), "{hidden}");
        }
        let failure = guest
            .get("/guide/jazz/?q=one&q=two")
            .await?
            .expect_status(400);
        assert!(
            failure
                .header("content-type")
                .unwrap()
                .starts_with("text/html")
        );
        guest.get("/guide/..%2Fjazz/").await?.expect_status(404);
        guest
            .get("/guide/jazz/?q=live&page=0")
            .await?
            .expect_status(400);
        // The previous page and its JSON counterpart keep the same track
        // and search term, even when a visitor opens an empty page directly.
        let later = guest
            .get("/guide/jazz/?q=live+%26&page=2")
            .await?
            .expect_status(200);
        let html = later.text()?.replace("&#x2f;", "/").replace("&amp;", "&");
        assert!(html.contains(r#"href="/guide/jazz/?q=live+%26&page=1""#));
        assert!(html.contains(r#"href="/api/guide/jazz/?q=live+%26&page=2""#));
        assert!(!html.contains("page=3"));
        let first = guest
            .get("/api/guide/jazz/?q=live+%26&page=1")
            .await?
            .expect_status(200);
        assert_eq!(first.json()?, list);
    }
    #[cfg(not(feature = "html"))]
    {
        guest.get("/guide/jazz/").await?.expect_status(404);
        c.get("/admin/").await?.expect_status(404);
        c.get("/admin/presentations/pages/review/")
            .await?
            .expect_status(404);
        // The submissions resource remains mounted without the inline admin.
        c.get("/admin/presentations/").await?.expect_status(404);
        let created = c
            .post_json(
                "/api/presentations/",
                json!({"event":"2","title":"Special guest","speaker":"Kang"}),
            )
            .await?
            .expect_status(201)
            .json()?;
        assert_eq!(created["status"], "pending");
        let key = created["id"].as_str().unwrap();
        guest
            .get(&format!("/api/presentations/{key}/"))
            .await?
            .expect_status(404);
        for action in ["approve", "reject"] {
            let path = format!("/api/presentations/{{id}}/{action}/");
            assert!(spec["paths"][&path]["post"].is_object());
        }
    }
    // An editorial decision takes effect immediately even for a returning visitor.
    c.patch_json("/api/events/1/", json!({"version":1,"approved":null}))
        .await?
        .expect_status(200);
    assert_eq!(guest.get(api).await?.json()?["items"], json!([]));
    app.close().await
}

#[test]
fn management_registration_rejects_duplicates_and_builtin_names() -> Result<()> {
    use nuages::App;

    let root = tempfile::tempdir()?;
    let install =
        |app: App| app.management("notify", &["name"], "Send a notice", async |_, _| Ok(()));
    App::new("Team")
        .module("schedule", install)
        .project(root.path())?;
    for site in [
        App::new("Team")
            .module("schedule", install)
            .module("schedule", |_| {
                panic!("duplicate module should never be installed")
            }),
        App::new("Team")
            .module("one", install)
            .module("two", install),
        App::new("Team").management("migrations", &[], "List", async |_, _| Ok(())),
        App::new("Team").management("assign", &["a", "a"], "Assign", async |_, _| Ok(())),
    ] {
        assert!(matches!(
            site.project(root.path()),
            Err(nuages::Error::Schema(_))
        ));
    }
    Ok(())
}

#[tokio::test]
async fn checks_distinguish_offline_deploy_and_read_only_database_inspection() -> Result<()> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use std::process::Command;

    let root = tempfile::tempdir()?;
    let cli = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agenda"));
        cmd.current_dir(root.path())
            .args(args)
            .env_remove("DATABASE_URL")
            .env_remove("NUAGES_ORIGIN")
            .env_remove("NUAGES_BIND")
            .env_remove("AGENDA_CURSOR_KEY")
            .env_remove("AGENDA_LOCAL_SMTP_PORT");
        cmd
    };
    let report = |cmd: &mut Command, ok: bool| -> Result<serde_json::Value> {
        let out = cmd.output()?;
        assert_eq!(out.status.success(), ok);
        for bytes in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains("PRIVATE_VALUE"));
            assert!(!text.contains(root.path().to_str().unwrap()));
        }
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        assert_eq!(v["ok"], ok);
        assert_eq!(v["version"], 1);
        assert!(!v["binary"].as_str().unwrap().contains('/'));
        Ok(v)
    };
    let plain = report(
        cli(&["check", "--format", "json"])
            .env("DATABASE_URL", "invalid/PRIVATE_VALUE")
            .env("NUAGES_BIND", "PRIVATE_VALUE"),
        true,
    )?;
    assert_eq!(plain["database"], "not_requested");
    let deploy = report(&mut cli(&["check", "--deploy", "--format", "json"]), true)?;
    assert_eq!(deploy["deploy"], true);
    assert!(plain.get("request_admission").is_none());
    assert!(plain.get("password_capacity").is_none());
    let admission = &deploy["request_admission"];
    let active = admission.get("active").unwrap();
    let queued = admission["queued"].as_u64().unwrap();
    let reserve = admission["read_reserve"].as_u64().unwrap();
    let writes = admission["write_reserve"].as_u64().unwrap();
    let wait: std::time::Duration = serde_json::from_value(admission["wait_timeout"].clone())?;
    assert!(!wait.is_zero());
    if active.is_null() {
        assert_eq!((queued, reserve, writes), (0, 0, 0));
    } else {
        assert!(reserve + writes < active.as_u64().unwrap());
    }
    let capacity = &deploy["password_capacity"];
    assert!(capacity["workers"].as_u64().unwrap() > 0);
    assert_eq!(
        capacity.get("queue_capacity"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(capacity.get("max_wait"), Some(&serde_json::Value::Null));
    assert!(capacity["peak_argon2_mib"].as_u64().unwrap() > 0);
    let issues = deploy["issues"].as_array().unwrap();
    for code in ["nuages.deploy.https", "agenda.directory.disabled"] {
        assert!(
            issues
                .iter()
                .any(|v| v["code"] == code && v["severity"] == "warning")
        );
        assert!(
            plain["issues"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v["code"] != code)
        );
    }
    let args = ["check", "--database", "--deploy", "--format", "json"];
    let bad = report(
        cli(&args)
            .env("AGENDA_CURSOR_KEY", "PRIVATE_VALUE")
            .env("NUAGES_ORIGIN", "https://bad.example/PRIVATE_VALUE")
            .env("NUAGES_BIND", "PRIVATE_VALUE")
            .env("DATABASE_URL", "invalid://PRIVATE_VALUE"),
        false,
    )?;
    assert_eq!(bad["database"], "skipped");
    assert!(bad.get("request_admission").is_none());
    assert!(bad.get("password_capacity").is_none());
    for code in [
        "agenda.directory.key",
        "nuages.deploy.bind",
        "nuages.app.origin",
        "nuages.database.url",
    ] {
        assert!(
            bad["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["code"] == code)
        );
    }
    let human = cli(&["check", "--deploy"]).output()?;
    assert!(human.status.success());
    let text = String::from_utf8_lossy(&human.stdout);
    let active = active
        .as_u64()
        .map_or_else(|| "unset".to_owned(), |n| n.to_string());
    assert!(text.contains(&format!(
        "HTTP request admission (active={active}, queued={queued}, read_reserve={reserve}, write_reserve={writes}, wait_timeout={wait:?})"
    )));
    assert!(text.contains("Password capacity per Auth"));
    assert!(text.contains("queue_capacity=unset"));
    assert!(text.contains("max_wait=unset"));
    assert!(String::from_utf8_lossy(&human.stderr).contains("agenda.directory.disabled"));
    let database = ["check", "--format", "json", "--database"];
    let reason = |result: &serde_json::Value, detail: &str| {
        assert_eq!(result["database"], "failed");
        let verification: Vec<_> = result["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["code"] == "nuages.database.verify")
            .collect();
        assert_eq!(verification.len(), 1);
        assert_eq!(verification[0]["severity"], "error");
        assert_eq!(verification[0]["detail"], detail);
        assert!(!verification[0]["hint"].as_str().unwrap().is_empty());
    };
    let missing = report(&mut cli(&database), false)?;
    reason(&missing, "migration_files");
    assert_eq!(missing["engine"], "sqlite");
    assert!(root.path().read_dir()?.next().is_none());
    assert!(cli(&["migrations", "make"]).output()?.status.success());
    // Once the local chain is valid, a missing database is a different
    // problem. Checking it must not initialize the file.
    let absent = root.path().join("absent_PRIVATE_VALUE.db");
    let url = format!("sqlite://{}", absent.display());
    reason(
        &report(cli(&database).env("DATABASE_URL", &url), false)?,
        "database_unavailable",
    );
    assert!(!absent.exists());

    // A malformed local file takes precedence over opening even a
    // syntactically valid URL. Do not log its contents or full path.
    let extra = root.path().join("migrations/000002.json");
    std::fs::File::create_new(&extra)?;
    std::fs::write(&extra, br#"{"invalid":"PRIVATE_VALUE"}"#)?;
    reason(
        &report(cli(&database).env("DATABASE_URL", &url), false)?,
        "migration_files",
    );
    let human = cli(&["check", "--database"])
        .env("DATABASE_URL", &url)
        .output()?;
    assert!(!human.status.success());
    let text = String::from_utf8_lossy(&human.stderr);
    assert!(
        text.contains("[nuages.database.verify] (migration_files)")
            && text.contains("nuages migrations check")
    );
    assert!(!text.contains("PRIVATE_VALUE") && !text.contains(root.path().to_str().unwrap()));
    assert!(!absent.exists());
    std::fs::remove_file(extra)?;

    // An explicit, already existing SQLite file with no installed
    // migrations must stay untouched even when verification fails.
    let other = root.path().join("PRIVATE_VALUE.db");
    std::fs::File::create_new(&other)?;
    let pending = report(
        cli(&database).env("DATABASE_URL", format!("sqlite://{}", other.display())),
        false,
    )?;
    reason(&pending, "installed_schema");
    assert!(pending["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "nuages.database.verify"
            && issue["hint"]
                .as_str()
                .unwrap()
                .contains("migrations constraints --verify")
    }));
    assert_eq!(other.metadata()?.len(), 0);
    assert!(
        cli(&["migrations", "check"])
            .env("DATABASE_URL", "invalid://PRIVATE_VALUE")
            .output()?
            .status
            .success()
    );
    assert!(cli(&["migrations", "apply"]).output()?.status.success());
    let db = agenda::app().project(root.path())?.database_path().unwrap();
    let saved = std::fs::read(&db)?;
    let applied = report(&mut cli(&database), true)?;
    assert_eq!(applied["database"], "passed");
    assert!(
        applied["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|issue| issue.get("detail").is_none())
    );
    assert_eq!(saved, std::fs::read(&db)?);

    // Introduce real DDL drift in a separate installation. Its table
    // definition and filename must not become part of the safe report.
    let altered = root.path().join("changed_PRIVATE_VALUE.db");
    std::fs::copy(&db, &altered)?;
    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&altered)).await?;
    sqlx::query("ALTER TABLE agenda_event ADD COLUMN PRIVATE_VALUE TEXT")
        .execute(&mut conn)
        .await?;
    conn.close().await?;
    let saved = std::fs::read(&altered)?;
    reason(
        &report(
            cli(&database).env("DATABASE_URL", format!("sqlite://{}", altered.display())),
            false,
        )?,
        "installed_schema",
    );
    assert_eq!(saved, std::fs::read(altered)?);
    Ok(())
}

#[tokio::test]
async fn management_help_needs_no_database_and_viewer_uses_the_selected_project() -> Result<()> {
    use std::process::Command;

    let root = tempfile::tempdir()?;
    let cli = |args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agenda"));
        cmd.current_dir(root.path())
            .args(args)
            .env_remove("DATABASE_URL")
            .env_remove("NUAGES_ORIGIN")
            .env_remove("AGENDA_CURSOR_KEY")
            .env_remove("AGENDA_LOCAL_SMTP_PORT");
        cmd
    };
    let help = cli(&["app", "--help"])
        .env("DATABASE_URL", "not-a-connection")
        .output()?;
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(help.status.success());
    assert!(
        text.contains("app viewer <username>") && text.contains("app invite <workshop> <username>")
    );
    let detail = cli(&["app", "viewer", "--help"]).output()?;
    assert!(detail.status.success());
    assert!(!String::from_utf8_lossy(&detail.stdout).contains("app invite"));
    let invalid = cli(&["app", "--help"])
        .env("AGENDA_CURSOR_KEY", "private-input")
        .output()?;
    assert!(!invalid.status.success());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-input"));
    for args in [
        &["app", "invite", "private-input"][..],
        &["app", "private-input"][..],
    ] {
        let invalid = cli(args).output()?;
        assert!(!invalid.status.success());
        assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-input"));
    }
    assert!(std::fs::read_dir(root.path())?.next().is_none());

    #[cfg(feature = "delivery")]
    let app = agenda::app_with_mailer(nuages::mail::Mailer::local());
    #[cfg(not(feature = "delivery"))]
    let app = agenda::app();
    // A nondefault file catches accidental use of the CLI process's default DB.
    let db = root.path().join("agenda-commands.sqlite3");
    let url = format!("sqlite://{}", db.display());
    let project = app.database_url(&url).project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    app.auth()?
        .create_user("visitor", &nuages::UuidKey::<()>::new_v4()?.to_string())
        .await?;
    app.close().await;
    let granted = cli(&["app", "viewer", "visitor"])
        .env("DATABASE_URL", &url)
        .output()?;
    assert!(granted.status.success());
    let app = project.start().await?;
    let user = app.auth()?.find_user("visitor").await?;
    assert!(user.is_staff() && user.can("agenda.view") && !user.can("agenda.manage"));
    app.close().await;
    // The short standalone form reaches the same guard against changing existing staff.
    let repeated = cli(&["viewer", "visitor"])
        .env("DATABASE_URL", &url)
        .output()?;
    assert!(!repeated.status.success());
    assert!(String::from_utf8_lossy(&repeated.stderr).contains("non-staff"));
    Ok(())
}

#[tokio::test]
async fn account_profile_belongs_to_the_session_and_never_changes_the_login_payload() -> Result<()>
{
    let app = agenda::app().test().await?;
    let owner = app.test_user("attendee").await?;
    let mut user = owner.login().await?;
    let colleague = app.test_user("colleague").await?;
    let mut peer = colleague.login().await?;
    let mut guest = app.client();
    #[cfg(feature = "html")]
    {
        guest.get("/profile/").await?.expect_status(401);
        let first = user.get("/profile/").await?.expect_status(303);
        assert_eq!(first.header("location"), Some("/profiles/new/"));
        let page = user.get("/events/").await?.expect_status(200);
        let html = page.text()?.replace("&#x2f;", "/");
        assert!(html.contains("@attendee") && html.contains("href=\"/profile/\""));
    }
    user.post_json(
        "/api/profiles/",
        json!({"owner":colleague.public_id(),"badge_name":"Other"}),
    )
    .await?
    .expect_status(403);
    let profile = user
        .post_json(
            "/api/profiles/",
            json!({"badge_name":"Ari", "introduction":"Private note"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert!(profile.get("owner").is_none());
    let id = profile["id"].as_str().unwrap();
    let path = format!("/api/profiles/{id}/");
    user.post_json("/api/profiles/", json!({"badge_name":"Second"}))
        .await?
        .expect_status(409);
    for visitor in [&mut peer, &mut guest] {
        visitor.get(&path).await?.expect_status(404);
        assert_eq!(
            visitor
                .get("/api/profiles/")
                .await?
                .expect_status(200)
                .json()?["items"],
            json!([])
        );
    }
    peer.patch_json(&path, json!({"version":1,"badge_name":"Different"}))
        .await?
        .expect_status(404);
    #[cfg(feature = "html")]
    {
        let edit = format!("/profiles/{id}/edit/");
        assert_eq!(
            user.get("/profile/")
                .await?
                .expect_status(303)
                .header("location"),
            Some(edit.as_str())
        );
        assert_eq!(
            peer.get("/profile/")
                .await?
                .expect_status(303)
                .header("location"),
            Some("/profiles/new/")
        );
        peer.get(&edit).await?.expect_status(404);
    }
    user.patch_json(&path, json!({"version":1,"badge_name":"Ari Kim"}))
        .await?
        .expect_status(200);
    assert_eq!(
        user.get("/api/session/").await?.json()?["user"],
        json!({"id":owner.public_id(),"username":"attendee"})
    );
    app.close().await
}

#[cfg(feature = "html")]
#[test]
fn account_profile_rejects_unprotected_or_parameterized_destinations() -> Result<()> {
    use nuages::prelude::*;
    let root = tempfile::tempdir()?;
    let page = |path| Route::page("me", path, |_| async { Response::html(200, String::new()) });
    for route in [
        page("/profile/").public(),
        page("/me/{id}/"),
        page("/profile/").query(QueryParam::text("name").required()),
    ] {
        let site = App::new("Directory")
            .accounts(Accounts::username())
            .profile_route("me")
            .route(route);
        assert!(matches!(site.project(root.path()), Err(Error::Schema(_))));
    }
    Ok(())
}
