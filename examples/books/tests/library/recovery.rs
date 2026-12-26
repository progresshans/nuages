//! Inspect the SQLite file offline so the migration's own reader cannot
//! accidentally hide a partial result, a changed source or an orphan.
use super::{PRESS_LIST, STEP, previous};
use nuages::{Project, prelude::*};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

async fn open(project: &Project) -> Result<SqliteConnection> {
    let file = project.database_path().ok_or(Error::Internal)?;
    Ok(SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(file)).await?)
}

async fn fresh() -> Result<()> {
    let root = tempfile::tempdir()?;
    let site = books_app::app().project(root.path())?;
    site.migrations().make()?;
    site.migrations().make_data(STEP, 1)?;
    site.migration_command("apply").await?;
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
    staff
        .delete(&format!(
            "{PRESS_LIST}{}/?version=1",
            press["id"].as_str().unwrap()
        ))
        .await?
        .expect_status(409);
    app.close().await;
    Ok(())
}

pub(super) async fn fresh_and_retry() -> Result<()> {
    fresh().await?;
    let root = tempfile::tempdir()?;
    let old = previous::app().project(root.path())?;
    old.migrations().make()?;
    old.migration_command("apply").await?;
    let app = old.start().await?;
    let owner = app.test_user("reader").await?.id();
    app.close().await;
    let bad = "길".repeat(256);
    let mut conn = open(&old).await?;
    // The oversized source appears after a full page has already been copied.
    sqlx::query(
        "WITH RECURSIVE source(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM source WHERE n < 130)
         INSERT INTO library_book(title,owner_id,publisher)
         SELECT 'book-' || n, ?, CASE WHEN n=130 THEN ? ELSE '  연꽃  ' END FROM source",
    )
    .bind(owner)
    .bind(&bad)
    .execute(&mut conn)
    .await?;
    conn.close().await?;

    let site = books_app::app().project(root.path())?;
    site.migrations().make()?;
    site.migration_command("apply").await?;
    let file = site.migrations().make_data(STEP, 1)?.unwrap();
    let bytes = std::fs::read(&file)?;
    let Err(Error::Schema(reason)) = site.migration_command("apply").await else {
        panic!("expected an oversized publisher on the second page");
    };
    assert!(reason.contains("130") && !reason.contains(&bad));
    let mut conn = open(&site).await?;
    let partial: (i64, i64) = sqlx::query_as(
        "SELECT COUNT(press_id), (SELECT COUNT(*) FROM library_publisher) FROM library_book",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(partial, (0, 0));
    let result =
        sqlx::query("UPDATE library_book SET publisher='연꽃' WHERE id=130 AND publisher=?")
            .bind(&bad)
            .execute(&mut conn)
            .await?;
    assert_eq!(result.rows_affected(), 1);
    conn.close().await?;
    site.migration_command("apply").await?;
    assert_eq!(std::fs::read(file)?, bytes);
    let mut conn = open(&site).await?;
    let linked: (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(DISTINCT b.press_id), MAX(b.version)
         FROM library_book b JOIN library_publisher p ON b.press_id=p.id WHERE p.name='연꽃'",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(linked, (130, 1, 1));
    let raw: String = sqlx::query_scalar("SELECT publisher FROM library_book WHERE id=1")
        .fetch_one(&mut conn)
        .await?;
    assert_eq!(raw, "  연꽃  ");
    conn.close().await?;
    Ok(())
}
