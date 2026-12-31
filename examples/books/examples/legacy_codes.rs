//! A trusted librarian can review an external catalog before importing
//! anything. The Books HTTP server, managed models and migrations are untouched.
use nuages::{Project, prelude::*};
use serde_json::{Value, json};

#[derive(Model)]
#[model(name = "legacy.Edition", table = "legacy_editions")]
struct Edition {
    id: Key<Self>,
    #[column(max_len = 24)]
    code: String,
}

#[derive(Model)]
#[model(
    name = "legacy.CopyCode",
    table = "legacy_copies",
    primary_key(branch, accession)
)]
struct CopyCode {
    #[column(max_len = 24)]
    branch: String,
    accession: i64,
    #[column(max_len = 24)]
    code: String,
}

async fn copy(project: &Project, branch: String, accession: i64) -> Result<String> {
    project
        .existing()
        .partial_composite::<CopyCode>()
        .read(async |tx| {
            let row = CopyCode::query().get_in(tx, (branch, accession)).await?;
            Ok(row.code)
        })
        .await
}

async fn codes(project: &Project, number: u32) -> Result<Page<Value>> {
    project
        .existing()
        .partial::<Edition>()
        .read(async |tx| {
            let columns = Edition::cols();
            let rows = Edition::query()
                .order_by_expr(columns.id.asc())
                .project((columns.id, columns.code))
                .page(tx, number, 20)
                .await?;
            Ok(rows.map(|(id, code)| json!({ "id": id, "code": code })))
        })
        .await
}

#[tokio::main]
async fn main() -> Result<()> {
    let url = std::env::var("DATABASE_URL").map_err(|_| Error::Invalid("DATABASE_URL required"))?;
    let mut args = std::env::args().skip(1);
    let first = args.next();
    let project = books_app::app().database_url(&url).project(".")?;
    if first.as_deref() == Some("copy") {
        let branch = args
            .next()
            .filter(|s| !s.is_empty())
            .ok_or(Error::Invalid("branch"))?;
        let accession = args
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|_| args.next().is_none())
            .ok_or(Error::Invalid("accession"))?;
        let code = copy(&project, branch, accession).await?;
        println!("{}", json!({ "code": code }));
        return Ok(());
    }
    let number = first
        .as_deref()
        .unwrap_or("1")
        .parse::<u32>()
        .ok()
        .filter(|&page| page > 0 && args.next().is_none())
        .ok_or(Error::Invalid("legacy_codes [page]"))?;
    println!(
        "{}",
        serde_json::to_string_pretty(&codes(&project, number).await?)?
    );
    Ok(())
}

#[cfg(all(test, feature = "sqlite"))]
#[tokio::test]
async fn reads_only_the_catalog_keys_and_preserves_the_external_file() -> Result<()> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    let root = tempfile::tempdir()?;
    let path = root.path().join("external.sqlite3");
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await?;
    sqlx::raw_sql(
        "CREATE TABLE legacy_editions(
       id INTEGER PRIMARY KEY, code VARCHAR(24) NOT NULL, active BOOLEAN NOT NULL,
       amount DECIMAL(10,2), sold_at TIMESTAMP, unit_id INTEGER NOT NULL
    );
    INSERT INTO legacy_editions VALUES (1, 'SKU-A', 1, 14.25, NULL, 31);
    CREATE TABLE legacy_copies (
        accession INTEGER NOT NULL, branch VARCHAR(24) NOT NULL, code VARCHAR(24) NOT NULL,
        notes BLOB, PRIMARY KEY (branch, accession)
    );
    INSERT INTO legacy_copies VALUES (7, 'East', 'SKU-A', NULL), (7, 'West', 'SKU-B', NULL);",
    )
    .execute(&mut db)
    .await?;
    db.close().await?;
    let original = std::fs::read(&path)?;
    let project = books_app::app()
        .database_url(&format!("sqlite://{}", path.display()))
        .project(root.path())?;
    let page = codes(&project, 1).await?;
    assert_eq!(page.items, [json!({"id":"1", "code":"SKU-A"})]);
    assert!(!page.has_next);
    assert_eq!(copy(&project, "East".into(), 7).await?, "SKU-A");
    assert_eq!(copy(&project, "West".into(), 7).await?, "SKU-B");
    assert!(matches!(
        copy(&project, "East".into(), 9).await,
        Err(Error::NotFound)
    ));
    assert_eq!(std::fs::read(&path)?, original);
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    assert!(!project.has_direct_access::<Edition>());
    Ok(())
}
