//! Retain a complete, applied publisher history on both sides. One branch
//! contains an actual author credit before the loan branch is brought in.
use super::{Client, Path, Project, Result, Value, fs, json, login, project};

pub(super) const AUTHORS: &str = "/api/books/1/authors/";
pub(super) const LOANS: &str = "/api/books/1/loans/";

pub(super) async fn attach(
    staff: &mut Client,
    path: &str,
    code: &str,
    expected: u16,
) -> Result<Value> {
    staff
        .post_json(path, json!({"code":code, "name":"  Robin  "}))
        .await?
        .expect_status(expected)
        .json()
}

pub(super) async fn record_branches(
    root: &Path,
    database: Option<&str>,
    password: &str,
) -> Result<(Project, Value)> {
    let incoming = tempfile::tempdir()?;
    let source = incoming.path().join("migrations");
    let catalog = books_app::catalog().project(root)?;
    assert_eq!(catalog.migrations().branch_to(&source, None)?, 5);

    // The other branch authors files only. It never uses the live DB.
    let loans = books_app::with_loans().project(incoming.path())?;
    let remote = loans.migrations().make()?.unwrap();
    let authors = project(books_app::with_authors(), root, database)?;
    let local = authors.migrations().make()?.unwrap();
    assert_eq!(local.file_name(), remote.file_name());
    let left = fs::read(&local)?;
    let right = fs::read(&remote)?;
    assert_ne!(left, right);
    authors.migration_command("apply").await?;
    let app = authors.start().await?;
    let mut staff = login(&app, "librarian", password).await?;
    let credit = attach(&mut staff, AUTHORS, " R-1 ", 201).await?;
    assert_eq!(credit["name"], "Robin");
    app.close().await;

    let combined = project(books_app::app(), root, database)?;
    let files = combined.migrations();
    assert!(
        files
            .preview_ordered_merge(&source)?
            .contains("library.Loan")
    );
    let review = files.review_merge(&source)?;
    assert_eq!(review.common.id, 5);
    assert_eq!(review.local[0].migration.id, 6);
    assert_eq!(review.incoming[0].migration.id, 6);
    assert_eq!(review.append[0].migration.id, 7);
    assert_eq!(review.append[0].parent.checksum, review.local[0].checksum);
    let pin = review.fingerprint.unwrap();
    let [merged]: [std::path::PathBuf; 1] =
        files.merge_reviewed(&source, &pin)?.try_into().unwrap();
    assert!(files.merge_reviewed(&source, &pin).is_err());
    assert_eq!(
        files.rollout_from(6)?.through_checksum.as_ref(),
        Some(&review.append[0].checksum)
    );
    assert_eq!(fs::read(local)?, left);
    assert_eq!(fs::read(remote)?, right);
    assert!(files.merge_ordered_from(&source)?.is_empty());
    files.check_history()?;

    let blank = tempfile::tempdir()?;
    let fresh = books_app::app().project(blank.path())?;
    let initial = fresh.migrations().make()?.unwrap();
    let upgraded: Value = serde_json::from_slice(&fs::read(merged)?)?;
    let direct: Value = serde_json::from_slice(&fs::read(initial)?)?;
    assert_eq!(upgraded["after"], direct["after"]);

    // The partial install must still execute the pending loan step. The
    // squash cannot turn an existing data set into an empty installation.
    let manifest = files.squash(7)?;
    assert!(combined.migration_squashed("apply").await.is_err());
    combined.migration_command("apply").await?;
    let status = combined.migration_command("status").await?;
    assert_eq!(
        status
            .lines()
            .filter(|line| line.contains(" applied "))
            .count(),
        7
    );
    assert_eq!(fs::read_to_string(manifest)?, files.preview_squash(7)?);
    Ok((combined, credit))
}

// Preserve one deployed branch and its actual credit. Only the common
// catalog, without the host's article tables, is needed by the loan author.
#[cfg(feature = "sqlite")]
#[tokio::test]
async fn join_author_and_loan_apps_via_the_books_cli() -> Result<()> {
    use nuages::data::AppMigration;
    let root = tempfile::tempdir()?;
    let other = tempfile::tempdir()?;
    let source = other.path().join("migrations");
    let dir = source.to_str().unwrap();
    let cli = |args: &[&str]| -> Result<Vec<u8>> {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_books"))
            .current_dir(root.path())
            .env_remove("BOOKS_MIGRATION_STAGE")
            .env_remove("NUAGES_ORIGIN")
            .env_remove("DATABASE_URL")
            .arg("migrations")
            .args(args)
            .output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(out.stdout)
    };
    let catalog = books_app::catalog().project(root.path())?;
    for (app, name) in [
        ("nuages", "services"),
        ("library", "catalog"),
        ("board", "articles"),
    ] {
        catalog
            .migrations()
            .make_app(&AppMigration::new(app, name))?;
    }
    cli(&["branch", dir, "--at", "library.catalog"])?;
    assert!(!source.join("apps/board").exists());
    let remote = books_app::with_loans().project(other.path())?;
    let loan = remote
        .migrations()
        .make_app(&AppMigration::new("library", "loans"))?
        .unwrap();
    let authors = books_app::with_authors().project(root.path())?;
    authors
        .migrations()
        .make_app(&AppMigration::new("library", "authors"))?;
    authors.migration_command("apply").await?;
    let deployed = authors.migration_command("status").await?;
    let app = authors.start().await?;
    let clerk = app.test_user("clerk").await?;
    app.auth()?
        .provision_staff(clerk.id(), "staff", "library.manage")
        .await?;
    let mut staff = clerk.login().await?;
    staff
        .post_json("/api/books/", json!({"title":"Shared", "is_public":true}))
        .await?
        .expect_status(201);
    let credit = attach(&mut staff, AUTHORS, "branch", 201).await?;
    app.close().await;

    let review: Value = serde_json::from_slice(&cli(&["merge", dir, "--apps"])?)?;
    assert_eq!(review["joins"]["library"], json!(["authors", "loans"]));
    let fingerprint = review["fingerprint"].as_str().unwrap();
    cli(&["merge", dir, "--apps", "--write", "--reviewed", fingerprint])?;
    assert_eq!(
        fs::read(loan)?,
        fs::read(root.path().join("migrations/apps/library/loans.json"))?
    );
    let site = books_app::app().project(root.path())?;
    assert!(site.migration_command("check").await.is_err());
    cli(&["make", "--app", "library", "--name", "joined", "--join"])?;
    site.migration_app("apply", "library", "joined").await?;
    let status = site.migration_command("status").await?;
    for row in deployed.lines().filter(|row| row.contains(" applied ")) {
        assert!(status.lines().any(|current| current == row), "{status}");
    }
    let check = || -> Result<Value> { Ok(serde_json::from_slice(&cli(&["status", "--json"])?)?) };
    let before = check()?;
    assert_eq!(
        before,
        serde_json::to_value(site.migration_status().await?)?
    );
    let joined = before["entries"].as_array().unwrap().last().unwrap();
    assert_eq!(joined["app"], json!({"app":"library","name":"joined"}));
    assert_eq!(joined["state"], "applied");
    // The join can be undone without undoing either data-bearing branch.
    cli(&["plan", "--unapply", "library.joined"])?;
    cli(&["revert", "--unapply", "library.joined"])?;
    let after = check()?;
    let entries = after["entries"].as_array().unwrap();
    assert_eq!(entries[entries.len() - 3]["state"], "unapplied");
    assert_eq!(entries[entries.len() - 2]["undo_of"], joined["id"]);
    assert_eq!(entries[entries.len() - 1]["state"], "pending");
    cli(&["apply", "--target", "library.joined"])?;
    let app = site.start().await?;
    let mut reader = app.test_user("reader").await?.login().await?;
    assert_eq!(reader.get(AUTHORS).await?.json()?["items"], json!([credit]));
    let receipt = reader
        .post_json(LOANS, json!({}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(receipt["book_id"], "1");
    app.close().await;
    Ok(())
}
