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
    let number = args
        .next()
        .as_deref()
        .unwrap_or("1")
        .parse::<u32>()
        .ok()
        .filter(|&page| page > 0 && args.next().is_none())
        .ok_or(Error::Invalid("legacy_codes [page]"))?;
    let project = books_app::app().database_url(&url).project(".")?;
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
    INSERT INTO legacy_editions VALUES (1, 'SKU-A', 1, 14.25, NULL, 31);",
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
    assert_eq!(std::fs::read(&path)?, original);
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
    assert!(!project.has_direct_access::<Edition>());
    Ok(())
}
