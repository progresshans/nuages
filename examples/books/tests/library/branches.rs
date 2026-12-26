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
    fs::create_dir(&source)?;
    for entry in fs::read_dir(root.join("migrations"))? {
        let file = entry?;
        if file.path().extension().is_some_and(|ext| ext == "json") {
            fs::copy(file.path(), source.join(file.file_name()))?;
        }
    }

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
    assert!(files.preview_merge(&source)?.contains("library.Loan"));
    let merged = files.merge_from(&source)?.unwrap();
    assert_eq!(fs::read(local)?, left);
    assert_eq!(fs::read(remote)?, right);
    assert!(files.merge_from(&source)?.is_none());
    files.check_history()?;

    let blank = tempfile::tempdir()?;
    let fresh = books_app::app().project(blank.path())?;
    let initial = fresh.migrations().make()?.unwrap();
    let upgraded: Value = serde_json::from_slice(&fs::read(merged)?)?;
    let direct: Value = serde_json::from_slice(&fs::read(initial)?)?;
    assert_eq!(upgraded["after"], direct["after"]);

    combined.migration_command("apply").await?;
    Ok((combined, credit))
}
