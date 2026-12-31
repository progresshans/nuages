#[path = "library/acquisitions.rs"]
mod acquisitions;
#[path = "library/branches.rs"]
mod branches;
#[path = "../../../crates/nuages/tests/support/isolated.rs"]
mod isolated;
#[cfg(feature = "html")]
#[path = "library/picker.rs"]
mod picker;
#[path = "library/preferences.rs"]
mod preferences;
#[path = "../examples/publisher_text/app.rs"]
mod previous;
#[path = "library/quotes.rs"]
mod quotes;
#[path = "library/reading.rs"]
mod reading;
#[cfg(feature = "sqlite")]
#[path = "library/recovery.rs"]
mod recovery;
#[path = "library/rollout.rs"]
mod rollout;
#[cfg(all(feature = "html", feature = "sqlite"))]
#[path = "library/shelves.rs"]
mod shelves;

use nuages::{Client, Project, prelude::*};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const STEP: &str = "library.split_publishers";
const RECONCILE: &str = "library.reconcile_publishers";
const PRESS_LIST: &str = "/api/staff/publishers/";

fn project(site: App, root: &Path, database: Option<&str>) -> Result<Project> {
    match database {
        Some(url) => site.database_url(url),
        None => site,
    }
    .project(root)
}

async fn login(app: &Application, name: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":name,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn seed(previous: &Project, password: &str) -> Result<Value> {
    previous.migrations().make()?;
    previous.migration_command("apply").await?;
    let app = previous.start().await?;
    let staff = app.auth()?.create_user("librarian", password).await?;
    app.auth()?
        .provision_staff(staff.id, "library", "library.manage")
        .await?;
    app.auth()?.create_user("reader", password).await?;
    let mut reader = login(&app, "reader", password).await?;
    for (title, publisher, public) in [
        ("Public", Some("  Day's Press  "), true),
        ("Secret", Some("비공개 출판사"), false),
        ("Shared", Some("Day's Press"), false),
        ("Blank", Some("   "), false),
        ("Unknown", None, false),
        ("Distinct", Some("day's press"), false),
    ] {
        reader.post_json("/api/books/",json!({
            "title":title, "publisher":publisher, "is_public":public, "published_on":"2024-02-29"
        })).await?.expect_status(201);
    }
    let mut staff = login(&app, "librarian", password).await?;
    let saved = staff
        .patch_json(
            "/api/books/1/",
            json!({"version":1,"staff_note":"내부 확인"}),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(saved["publisher"], "  Day's Press  ");
    assert_eq!(saved["version"], 2);
    app.close().await;
    Ok(saved)
}

fn record_links(links: &Project) -> Result<std::path::PathBuf> {
    let files = links.migrations();
    assert!(files.preview_data(STEP, 1).is_err());
    let changes = files.preview()?.unwrap().changes;
    assert!(changes.iter().any(
        |change| matches!(change,MigrationChange::AddColumn {model,column}
        if model == "library.Book" && column == "press_id")
    ));
    files.make()?.unwrap();
    let early = files.preview_data(RECONCILE, 1).unwrap_err();
    assert!(early.to_string().contains(STEP));
    let preview = files.preview_data(STEP, 1)?.unwrap();
    assert!(!preview.reversible);
    assert!(
        matches!(&preview.changes[..], [MigrationChange::Data {name, version:1, ..}] if name == STEP)
    );
    let file = files.make_data(STEP, 1)?.unwrap();
    assert!(files.make_data(STEP, 1)?.is_none());
    Ok(file)
}

fn catalog_cli(root: &Path, database: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_books"));
    command
        .current_dir(root)
        .env_remove("DATABASE_URL")
        .env_remove("NUAGES_ORIGIN")
        .env("BOOKS_MIGRATION_STAGE", "catalog")
        .arg("migrations");
    if let Some(url) = database {
        command.env("DATABASE_URL", url);
    }
    command
}

fn record_removal(root: &Path, links: &Project, current: &Project) -> Result<()> {
    links.migrations().make_data(RECONCILE, 1)?.unwrap();
    // The ordinary diff must never infer a destructive operation.
    assert!(current.migrations().make().is_err());
    let cli = |dry_run| -> Result<Vec<u8>> {
        let mut command = catalog_cli(root, None);
        command.arg("make");
        if dry_run {
            command.arg("--dry-run");
        }
        let out = command
            .args(["--drop-column", "library.Book", "publisher"])
            .output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(out.stdout)
    };
    let preview: Value = serde_json::from_slice(&cli(true)?)?;
    assert_eq!(
        preview["changes"],
        json!([{
            "op":"drop_column", "model":"library.Book", "table":"library_book", "column":"publisher"
        }])
    );
    assert_eq!(preview["reversible"], false);
    let id = preview["id"].as_u64().unwrap();
    let file = root.join(format!("migrations/{id:06}.json"));
    assert!(!file.exists());
    cli(false)?;
    current.migrations().check_history()?;

    // Compare the actual stored definitions without copying or editing the
    // upgrade history. The independent fresh test also applies the new schema.
    let blank = tempfile::tempdir()?;
    let fresh = books_app::catalog().project(blank.path())?;
    let initial = fresh.migrations().make()?.unwrap();
    let planned: Value = serde_json::from_slice(&fs::read(file)?)?;
    let direct: Value = serde_json::from_slice(&fs::read(initial)?)?;
    assert_eq!(planned["after"], direct["after"]);
    Ok(())
}

async fn author_queries(reader: &mut Client, id: i64, credits: &[Value]) -> Result<(u64, u64)> {
    let path = format!("/api/books/{id}/authors/");
    let (result, stats) = nuages::data::measure_queries(reader.get(&path)).await;
    let response = result?.expect_status(200);
    assert_eq!(
        response.json()?,
        json!({"items":credits, "page":1, "has_next":false})
    );
    assert!(stats.statements > 0 && stats.rows_returned > 0);
    println!(
        "NUAGES_BOOK_AUTHORS id={id} statements={} fetches={} rows_returned={} response_bytes={}",
        stats.statements,
        stats.fetches,
        stats.rows_returned,
        response.bytes().len()
    );
    // Crossing a database clock tick can renew the session with an UPDATE.
    // Compare every result-producing query, including empty publisher reads.
    Ok((stats.fetches, stats.rows_returned))
}

async fn verify(app: &Application, password: &str, saved: Value, credit: &Value) -> Result<()> {
    let mut guest = app.client();
    let public = guest
        .get("/api/books/1/")
        .await?
        .expect_status(200)
        .json()?;
    for field in [
        "id",
        "title",
        "owner",
        "published_on",
        "is_public",
        "version",
    ] {
        assert_eq!(public[field], saved[field]);
    }
    assert_eq!(public["owner"]["username"], "reader");
    let press = &public["press"];
    assert_eq!(press["name"], "Day's Press");
    assert_eq!(press.as_object().unwrap().len(), 2);
    // Project the owner and the policy-scoped publisher in the same
    // statement. The publisher picker must reuse that projected object.
    let (catalog, stats) = nuages::data::measure_queries(guest.get("/api/books/")).await;
    assert_eq!(
        catalog?.expect_status(200).json()?["items"][0]["press"],
        *press
    );
    assert_eq!(stats.fetches, 1);
    assert!(public.get("publisher").is_none() && public.get("staff_note").is_none());
    guest.get("/api/books/2/").await?.expect_status(404);
    assert_eq!(
        guest.get(PRESS_LIST).await?.expect_status(200).json()?["items"],
        json!([])
    );

    let mut reader = login(app, "reader", password).await?;
    let private = reader
        .get("/api/books/2/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(private["press"]["name"], "비공개 출판사");
    let hidden = private["press"]["id"].as_str().unwrap();
    let same = reader
        .get("/api/books/3/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(same["press"], *press);
    for id in [4, 5] {
        let book = reader
            .get(&format!("/api/books/{id}/"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(book.get("press"), Some(&Value::Null));
    }
    // The same owner reads one credited book, then two private books
    // with no credits. Only the first private book has a publisher.
    author_queries(&mut reader, 1, std::slice::from_ref(credit)).await?;
    let with_press = author_queries(&mut reader, 2, &[]).await?;
    let without_press = author_queries(&mut reader, 5, &[]).await?;
    assert_eq!(with_press, without_press);
    let other = reader
        .get("/api/books/6/")
        .await?
        .expect_status(200)
        .json()?;
    assert_ne!(other["press"]["id"], press["id"]);
    assert_eq!(
        reader.get("/api/my-books/").await?.json()?["items"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    for denied in [
        json!({"staff_note":"x","version":2}),
        json!({"publisher":"x","version":2}),
    ] {
        reader
            .patch_json("/api/books/1/", denied)
            .await?
            .expect_status(403);
    }
    let mut outsider = app.test_user("other").await?.login().await?;
    outsider.get("/api/books/2/").await?.expect_status(404);
    outsider
        .get(&format!("{PRESS_LIST}{hidden}/"))
        .await?
        .expect_status(404);
    for key in [hidden, "999999"] {
        outsider
            .post_json("/api/books/", json!({"title":"Guess","press_id":key}))
            .await?
            .expect_status(422);
    }
    let own = outsider
        .post_json(
            "/api/books/",
            json!({"title":"Allowed","press_id":press["id"]}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(own["press"], *press);
    assert!(own["id"].as_str().unwrap().parse::<u64>().unwrap() > 6);
    // The other reader can also see the public book, but did not register it.
    let mine = outsider
        .get("/api/my-books/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(mine["items"].as_array().unwrap().len(), 1);
    assert_eq!(mine["items"][0]["id"], own["id"]);

    let mut staff = login(app, "librarian", password).await?;
    assert_eq!(
        staff
            .get("/api/my-books/")
            .await?
            .expect_status(200)
            .json()?["items"],
        json!([])
    );
    let current = staff
        .get("/api/books/1/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(current["staff_note"], saved["staff_note"]);
    assert!(current.get("publisher").is_none());
    assert_eq!(app.audit("library.books", 1).await?.len(), 2);
    let names = staff.get(PRESS_LIST).await?.expect_status(200).json()?;
    assert_eq!(names["items"].as_array().unwrap().len(), 3);
    staff
        .post_json(PRESS_LIST, json!({"name":"  Day's Press "}))
        .await?
        .expect_status(409);
    for name in ["  ".to_owned(), "x".repeat(256)] {
        staff
            .post_json(PRESS_LIST, json!({"name":name}))
            .await?
            .expect_status(422);
    }
    #[cfg(feature = "html")]
    {
        let page = guest.get("/books/1/").await?.expect_status(200);
        assert!(page.text()?.contains("Press") && !page.text()?.contains("내부 확인"));
        reader.get("/admin/books/").await?.expect_status(403);
        staff.get("/admin/books/").await?.expect_status(200);
        staff.get("/admin/publishers/").await?.expect_status(200);
        picker::check(&mut guest, &mut outsider, &mut staff, &own, hidden).await?;
    }
    reading::authors(app, &mut staff, &mut outsider, credit).await?;
    reading::loans(app, &mut staff, reader, outsider).await
}

// Trusted maintenance snapshots over the disposable installation only.
// Keep these independent of both the Historical callbacks and the public
// resource policy. No external native column mapping is involved here.
async fn publisher_text(site: &Project) -> Result<Vec<(i64, Option<String>)>> {
    site.read_sql("SELECT id, publisher FROM library_book ORDER BY id")
        .fetch(|row| Ok((row.get("id")?, row.get("publisher")?)))
        .await
}

#[derive(PartialEq)]
struct LinkedBook {
    id: i64,
    owner: i64,
    title: String,
    published_on: Option<Date>,
    version: Revision,
    press_id: Option<i64>,
    press_name: Option<String>,
}

async fn linked_books(site: &Project) -> Result<Vec<LinkedBook>> {
    site.read_sql(
        "SELECT b.id, b.owner_id, b.title, b.published_on, b.version, b.press_id, p.name AS press_name
         FROM library_book b LEFT JOIN library_publisher p ON p.id = b.press_id ORDER BY b.id",
    )
    .fetch(|row| Ok(LinkedBook {
        id: row.get("id")?,
        owner: row.get("owner_id")?,
        title: row.get("title")?,
        published_on: row.get("published_on")?,
        version: row.get("version")?,
        press_id: row.get("press_id")?,
        press_name: row.get("press_name")?,
    }))
    .await
}

async fn exercise(database: Option<&str>) -> Result<()> {
    use nuages::data::MigrationState::{Applied, Pending};

    let root = tempfile::tempdir()?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let old = project(previous::app(), root.path(), database)?;
    let saved = seed(&old, &password).await?;
    let source = publisher_text(&old).await?;
    assert_eq!(source.len(), 6);
    let initial = root.path().join("migrations/000001.json");
    let original = fs::read(&initial)?;
    let links = project(books_app::publisher_links(), root.path(), database)?;
    let split = record_links(&links)?;
    let split_bytes = fs::read(&split)?;
    assert!(links.migration_command("plan").await?.contains(STEP));
    // Author the full chain first. The executable running the split has
    // already removed publisher from its current Book declaration.
    let catalog = || project(books_app::catalog(), root.path(), database);
    let current = catalog()?;
    record_removal(root.path(), &links, &current)?;
    let split_status = catalog_cli(root.path(), database)
        .args(["apply", "--target", "3"])
        .output()?
        .status;
    assert!(
        split_status.success(),
        "catalog split exited with {split_status}"
    );
    let checkpoint = current.migration_status().await?;
    assert!(
        checkpoint
            .entries
            .iter()
            .map(|entry| entry.state)
            .eq([Applied, Applied, Applied, Pending, Pending])
    );
    assert!(current.start().await.is_err());
    assert!(publisher_text(&current).await? == source);
    let linked = linked_books(&current).await?;
    assert_eq!(linked.len(), source.len());
    for (book, (id, original)) in linked.iter().zip(&source) {
        let expected = original
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        assert_eq!(book.id, *id);
        assert!(
            book.press_id.is_some() == expected.is_some() && book.press_name.as_deref() == expected
        );
    }
    drop(current);

    // Resume at the recorded boundary. Reconciliation must still see the
    // original physical column and its FK before removal in the same run.
    let current = catalog()?;
    assert!(current.migration_command("plan").await?.contains(RECONCILE));
    current.migration_command("apply").await?;
    assert_eq!(fs::read(split)?, split_bytes);
    current.migration_command("apply").await?;
    let applied = current.migration_status().await?;
    assert!(applied.entries.iter().all(|entry| entry.state == Applied));
    assert_eq!(applied.entries.len(), checkpoint.entries.len());
    for (before, after) in checkpoint.entries.iter().zip(&applied.entries) {
        assert_eq!(before.id, after.id);
        assert_eq!(before.checksum, after.checksum);
    }
    assert!(linked_books(&current).await? == linked);
    assert!(current.migration_command("revert").await.is_err());
    assert_eq!(fs::read(&initial)?, original);
    let (merged, credit) = branches::record_branches(root.path(), database, &password).await?;
    assert!(
        merged
            .migration_status()
            .await?
            .entries
            .starts_with(&applied.entries)
    );
    assert!(linked_books(&merged).await? == linked);
    let app = merged.start().await?;
    verify(&app, &password, saved, &credit).await?;
    app.close().await;
    preferences::exercise(root.path(), database, &password).await?;
    assert_eq!(fs::read(&initial)?, original);
    #[cfg(feature = "sqlite")]
    if current.database_path().is_some() {
        recovery::retry().await?;
    }
    Ok(())
}

fn app_history(root: &Path, database: Option<&str>) -> Result<Project> {
    let site = project(books_app::app(), root, database)?;
    let files = site.migrations();
    files.make_app(&AppMigration::new("nuages", "services"))?;
    files.make_app(&AppMigration::new("board", "articles"))?;
    files.make_app(&AppMigration::new("library", "catalog"))?;
    Ok(site)
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn compact_catalog_keeps_board_independent_and_supports_later_acquisitions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = app_history(root.path(), None)?;
    let output = Command::new(env!("CARGO_BIN_EXE_books"))
        .current_dir(root.path())
        .env_remove("BOOKS_MIGRATION_STAGE")
        .env_remove("NUAGES_ORIGIN")
        .env_remove("DATABASE_URL")
        .args(["migrations", "squash", "library.catalog"])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let preview: Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        preview["apps"],
        json!([
            {"app":"nuages","name":"services"}, {"app":"library","name":"catalog"}
        ])
    );
    let manifest = site
        .migrations()
        .squash("library.catalog".parse::<MigrationId>()?)?;
    assert_eq!(fs::read(&manifest)?, output.stdout);
    let plan = site.migration_squashed("plan").await?;
    assert!(
        plan.contains("Squashed installation through 000002") && plan.contains("board.articles"),
        "{plan}"
    );
    site.migration_squashed("apply").await?;
    let status = site.migration_command("status").await?;
    assert!(
        status.contains("000002 applied")
            && status.contains("000003 applied")
            && status.contains("board.articles"),
        "{status}"
    );
    use_library(&site, root.path(), None).await?;
    acquisitions::exercise(root.path(), None).await
}

async fn fresh(database: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = app_history(root.path(), database)?;
    site.migration_command("check").await?;
    // The library needs the account table. The host's articles are
    // independent, even though they sort before library on a fresh install.
    let plan = site.migration_app("plan", "library", "catalog").await?;
    assert!(plan.contains("nuages.services") && plan.contains("library.catalog"));
    assert!(!plan.contains("board.articles"));
    site.migration_app("apply", "library", "catalog").await?;
    assert!(site.start().await.is_err());
    site.migration_command("apply").await?;
    use_library(&site, root.path(), database).await?;
    acquisitions::exercise(root.path(), database).await?;
    quotes::exercise(root.path(), database).await
}

async fn preview_publisher(
    app: &Application,
    root: &Path,
    database: Option<&str>,
    id: &str,
) -> Result<()> {
    // Use the installed application binary against this test's private DB.
    // Neither the title nor a publisher's ID belongs in the report.
    let mut command = Command::new(env!("CARGO_BIN_EXE_books"));
    command
        .current_dir(root)
        .env_remove("BOOKS_MIGRATION_STAGE")
        .env_remove("NUAGES_ORIGIN")
        .env_remove("DATABASE_URL");
    if let Some(url) = database {
        command.env("DATABASE_URL", url);
    }
    let key = id.parse::<i64>().unwrap();
    let before = app.audit("library.publishers", key).await?;
    assert_eq!(before.len(), 1);
    let out = command
        .args(["preview-delete", "library.Publisher", id])
        .output()?;
    assert!(
        out.status.success(),
        "preview-delete failed: {}",
        out.status
    );
    let report: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(report["preview_only"], true);
    assert_eq!(report["authorization_checked"], false);
    assert!(report.get("id").is_none());
    assert!(!report.to_string().contains("봄"));
    let books = report["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["child"] == "library.Book" && r["column"] == "press_id")
        .unwrap();
    assert_eq!(books["on_delete"], "Restrict");
    assert_eq!(books["direct_rows"], 1);
    let after = app.audit("library.publishers", key).await?;
    assert_eq!(serde_json::to_value(after)?, serde_json::to_value(before)?);
    Ok(())
}

async fn use_library(site: &Project, root: &Path, database: Option<&str>) -> Result<()> {
    let app = site.start().await?;
    let clerk = app.test_user("clerk").await?;
    app.auth()?
        .provision_staff(clerk.id(), "staff", "library.manage")
        .await?;
    let mut staff = clerk.login().await?;
    let press = staff
        .post_json(PRESS_LIST, json!({"name":"  봄  "}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(press["name"], "봄");
    let book = staff
        .post_json(
            "/api/books/",
            json!({"title":"봄 소식","press_id":press["id"],"is_public":true}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(book["press"], json!({"id":press["id"],"name":"봄"}));
    preview_publisher(&app, root, database, press["id"].as_str().unwrap()).await?;
    staff
        .delete(&format!(
            "{PRESS_LIST}{}/?version=1",
            press["id"].as_str().unwrap()
        ))
        .await?
        .expect_status(409);
    reading::fresh(&mut staff).await?;
    app.close().await;
    Ok(())
}

// Exercise the original two branches on disk. Never open a database with
// the intermediate app. The new DB should run a single schema creation.
async fn compact(database: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path();
    previous::app().project(path)?.migrations().make()?;
    let links = books_app::publisher_links().project(path)?;
    record_links(&links)?;
    let catalog = books_app::catalog().project(path)?;
    record_removal(path, &links, &catalog)?;
    let incoming = tempfile::tempdir()?;
    let remote = incoming.path().join("migrations");
    catalog.migrations().branch_to(&remote, None)?;
    books_app::with_authors()
        .project(path)?
        .migrations()
        .make()?;
    books_app::with_loans()
        .project(incoming.path())?
        .migrations()
        .make()?;
    let site = project(books_app::app(), path, database)?;
    let files = site.migrations();
    assert_eq!(files.merge_ordered_from(remote)?.len(), 1);
    let digest = files.preview_squash(7)?;
    assert!(digest.contains(STEP) && digest.contains(RECONCILE));
    let manifest = files.squash(7)?;
    let plan = site.migration_squashed("plan").await?;
    assert!(plan.contains("000007") && !plan.contains("DROP COLUMN"));
    site.migration_squashed("apply").await?;
    let status = site.migration_command("status").await?;
    assert!(status.contains("000007 applied"));
    assert_eq!(
        status.lines().filter(|s| s.contains(" applied ")).count(),
        1
    );
    assert!(site.migration_to("revert", 6).await.is_err());
    site.migration_command("apply").await?;
    use_library(&site, path, database).await?;
    assert_eq!(fs::read_to_string(manifest)?, digest);
    let reopened = site.start().await?;
    assert_eq!(reopened.audit("library.Loan", 1).await?.len(), 2);
    reopened.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn books_on_project_sqlite() -> Result<()> {
    fresh(None).await?;
    exercise(None).await
}

#[tokio::test]
#[ignore = "use ./db test with NUAGES_TEST_ENGINE and its disposable DATABASE_URL"]
async fn books_on_isolated_database() -> Result<()> {
    exercise(Some(&isolated::database_url()?)).await
}

#[tokio::test]
#[ignore = "use ./db verify --books to give each history a separate database"]
async fn fresh_library_on_isolated_database() -> Result<()> {
    fresh(Some(&isolated::database_url()?)).await
}

#[tokio::test]
#[ignore = "use ./db verify --books to compare migrated, compact and direct installations"]
async fn compact_library_on_isolated_database() -> Result<()> {
    compact(Some(&isolated::database_url()?)).await
}
