//! Exercise the exact gap between planning a rewrite and reacquiring the
//! writer lock. A second connection changes the ledger without timing races.
use super::{Error, Migrations, Result};
use crate::data::{AppMigration, DataMigration, Historical, HistoricalValue, Key, Model};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

#[derive(Model)]
#[model(name = "work.Job", table = "serial_job")]
struct Job {
    id: Key<Self>,
    units: i64,
}

#[derive(Model)]
#[model(name = "work.Job", table = "serial_job", check(units >= 0))]
struct CheckedJob {
    id: Key<Self>,
    units: i64,
}

#[derive(Model)]
#[model(name = "stock.Part", table = "serial_part")]
struct Part {
    id: Key<Self>,
    units: i64,
}

async fn change(mut db: Historical<'_>, delta: i64) -> Result<()> {
    let rows = db.page(Part::NAME, None, 2).await?;
    let [part] = rows.as_slice() else {
        return Err(Error::Storage);
    };
    let units = part.integer("units")?.ok_or(Error::Storage)?;
    db.update(
        Part::NAME,
        part.id(),
        &[("units", HistoricalValue::Integer(units + delta))],
    )
    .await
}

async fn state(conn: &mut SqliteConnection) -> Result<(i64, i64, i64)> {
    let enabled: bool = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut *conn)
        .await?;
    assert!(enabled);
    Ok(sqlx::query_as(
        "SELECT j.units, p.units, (SELECT COUNT(*) FROM nuages_migrations)
         FROM serial_job j, serial_part p WHERE j.id=1 AND p.id=1",
    )
    .fetch_one(conn)
    .await?)
}

#[tokio::test]
async fn named_rewrite_never_replays_an_unrelated_change_after_a_writer_handoff() -> Result<()> {
    let root = tempfile::tempdir()?;
    let options = SqliteConnectOptions::new()
        .filename(root.path().join("app.sqlite3"))
        .foreign_keys(true)
        .create_if_missing(true);
    let mut first = SqliteConnection::connect_with(&options).await?;
    let mut other = SqliteConnection::connect_with(&options).await?;
    let files = root.path().join("migrations");
    let original = Migrations::new(&files).model::<Job>().model::<Part>();
    original.make()?.unwrap();
    original.apply(&mut first).await?;
    sqlx::query("INSERT INTO serial_job(units) VALUES (7)")
        .execute(&mut first)
        .await?;
    sqlx::query("INSERT INTO serial_part(units) VALUES (10)")
        .execute(&mut first)
        .await?;

    let latest = Migrations::new(&files)
        .model::<CheckedJob>()
        .model::<Part>()
        .data_migration(
            DataMigration::new("stock.adjust", 1, &[Part::NAME], |db| {
                Box::pin(change(db, 1))
            })
            .reverse(|db| Box::pin(change(db, -1))),
        );
    latest
        .make_app(&AppMigration::new("work", "guard"))?
        .unwrap();
    latest
        .make_app(&AppMigration::new("stock", "adjust").data("stock.adjust", 1))?
        .unwrap();
    let (stock, _) = latest.named_target("stock", "adjust", false)?;
    let (guard, _) = latest.named_target("work", "guard", false)?;
    let (undo, _) = latest.named_target("work", "guard", true)?;

    // A shorter, still-valid prefix used to cause an unrelated data
    // callback to run again to fill the old target position.
    assert_eq!(stock.apply(&mut other).await?, 1);
    assert_eq!(state(&mut first).await?, (7, 11, 2));
    let (prior, count) = guard.inspect(&mut first).await?;
    let original_path = prior.path(count, false)?;
    assert!(original_path.rebuilding());
    assert_eq!(latest.revert(&mut other).await?, 1);
    assert!(matches!(
        Migrations::relock(&prior, &mut first, &original_path).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(state(&mut first).await?, (7, 10, 1));

    // A longer valid prefix is also a different schedule. Repeating the
    // original command binds it to the new state and does no additional work.
    let (history, count) = guard.inspect(&mut first).await?;
    let path = history.path(count, false)?;
    assert_eq!(guard.apply(&mut other).await?, 1);
    // The first plan now has the right length but the wrong event at 2.
    assert!(matches!(
        Migrations::relock(&prior, &mut first, &original_path).await,
        Err(Error::Schema(_))
    ));
    assert!(matches!(
        Migrations::relock(&history, &mut first, &path).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(guard.apply(&mut first).await?, 0);
    assert_eq!(state(&mut first).await?, (7, 10, 2));

    // The guard now precedes stock in this installation. Named unapply
    // must not replay the separate stock step on the way to its inverse.
    assert_eq!(stock.apply(&mut other).await?, 1);
    let (history, count) = undo.inspect(&mut first).await?;
    let path = history.path(count, false)?;
    assert!(path.rebuilding());
    assert_eq!(latest.revert(&mut other).await?, 1);
    assert!(matches!(
        Migrations::relock(&history, &mut first, &path).await,
        Err(Error::Schema(_))
    ));
    assert_eq!(state(&mut first).await?, (7, 10, 2));
    assert!(
        sqlx::query("UPDATE serial_job SET units=-1")
            .execute(&mut first)
            .await
            .is_err()
    );
    assert_eq!(undo.apply(&mut first).await?, 1);
    assert_eq!(state(&mut first).await?, (7, 10, 3));
    sqlx::query("UPDATE serial_job SET units=-1")
        .execute(&mut first)
        .await?;
    assert_eq!(state(&mut first).await?, (-1, 10, 3));
    first.close().await?;
    other.close().await?;
    Ok(())
}
