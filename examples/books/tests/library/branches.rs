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
    let [merged]: [std::path::PathBuf; 1] = files.merge_ordered_from(&source)?.try_into().unwrap();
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
