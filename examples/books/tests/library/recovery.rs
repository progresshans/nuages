//! Inspect the SQLite file offline so the migration's own reader cannot
//! accidentally hide a partial result, a changed source or an orphan.
use super::{STEP, previous, record_removal};
use nuages::{Project, prelude::*};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

async fn open(project: &Project) -> Result<SqliteConnection> {
    let file = project.database_path().ok_or(Error::Internal)?;
    Ok(SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(file)).await?)
}

pub(super) async fn retry() -> Result<()> {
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

    let site = books_app::publisher_links().project(root.path())?;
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
    // A stale writer changes a name and another loses a link after split.
    // A partial scan of just the first page would give a false all-clear.
    sqlx::query("UPDATE library_book SET publisher='다른 이름' WHERE id=129")
        .execute(&mut conn)
        .await?;
    sqlx::query("UPDATE library_book SET press_id=NULL WHERE id=130")
        .execute(&mut conn)
        .await?;
    conn.close().await?;

    let current = books_app::catalog().project(root.path())?;
    record_removal(root.path(), &site, &current)?;
    for id in [129, 130] {
        let Err(Error::Schema(message)) = current.migration_command("apply").await else {
            panic!("unreconciled text must prevent dropping the column");
        };
        assert!(message.contains(&id.to_string()) && !message.contains("다른 이름"));
        let mut conn = open(&current).await?;
        let source: String = sqlx::query_scalar("SELECT publisher FROM library_book WHERE id=?")
            .bind(id)
            .fetch_one(&mut conn)
            .await?;
        assert_eq!(source, if id == 129 { "다른 이름" } else { "연꽃" });
        // Operator review has established that all 130 books share the press.
        let repair = if id == 129 {
            "UPDATE library_book SET publisher='연꽃' WHERE id=129 AND publisher='다른 이름'"
        } else {
            "UPDATE library_book SET press_id=(SELECT id FROM library_publisher WHERE name='연꽃') WHERE id=130 AND press_id IS NULL"
        };
        assert_eq!(
            sqlx::query(repair)
                .execute(&mut conn)
                .await?
                .rows_affected(),
            1
        );
        conn.close().await?;
    }
    current.migration_command("apply").await?;
    let mut conn = open(&current).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM pragma_table_info('library_book') WHERE name='publisher'"
        )
        .fetch_one(&mut conn)
        .await?,
        0
    );
    let final_state: (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(DISTINCT b.press_id), MAX(b.version)
         FROM library_book b JOIN library_publisher p ON b.press_id=p.id WHERE p.name='연꽃'",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(final_state, linked);
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&mut conn)
            .await?
            .is_empty()
    );
    conn.close().await?;
    Ok(())
}
