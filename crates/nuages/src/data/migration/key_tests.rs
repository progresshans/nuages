//! A live event catalog with bookings. The same history is exercised on the
//! local SQLite app and in the existing isolated server test.
mod column;
#[cfg(feature = "postgres")]
pub(super) use column::colliding_names;
pub(super) mod conditional;
pub(super) mod uuid;

use super::Migrations;
use crate::{
    Error, Result,
    data::{Key, Model, Ref},
    db::{self, Dialect, Pool},
};

macro_rules! event {
    ($name:ident, $model:literal, $table:literal $(, $key:meta)*) => {
        #[derive(Model)]
        #[model(name = $model, table = $table $(, $key)*)]
        struct $name {
            id: Key<Self>,
            #[column(max_len = 80)]
            title: String,
            #[column(max_len = 32)]
            room: Option<String>,
            #[column(min = -1)]
            seats: i64,
        }
    };
}

event!(Event, "agenda.Event", "agenda_event");
event!(
    Constrained,
    "agenda.Event",
    "agenda_event",
    index(seats),
    unique(room, title)
);
event!(Indexed, "agenda.Event", "agenda_event", index(seats));
event!(InitialIndex, "agenda.Gate", "agenda_gate", index(seats));
event!(Gate, "agenda.Gate", "agenda_gate");
event!(Fresh, "agenda.Fresh", "agenda_fresh");
event!(
    FreshKeys,
    "agenda.Fresh",
    "agenda_fresh",
    index(seats),
    unique(room, title)
);

#[derive(Model)]
#[model(name = "agenda.Reservation", table = "agenda_reservation")]
struct Reservation {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    event: Ref<Event>,
}

#[derive(Model)]
#[model(
    name = "agenda.Reservation",
    table = "agenda_reservation",
    index(event)
)]
struct ByEvent {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    event: Ref<Event>,
}

fn copy(base: &Migrations) -> Migrations {
    base.clone()
}

fn with_events<E: Model, R: Model>(base: &Migrations) -> Migrations {
    copy(base).model::<E>().model::<R>()
}

pub(super) async fn verify_index(
    pool: &Pool,
    table: &str,
    column: &str,
    indexed: bool,
) -> Result<()> {
    let sql = match pool.dialect() {
        Dialect::Sqlite => {
            "SELECT COUNT(*) FROM pragma_index_list(?) i,
            pragma_index_info(i.name) c WHERE c.name=?"
        }
        Dialect::Postgres => {
            "SELECT COUNT(*) FROM pg_index i JOIN pg_attribute a ON
            a.attrelid=i.indrelid AND a.attnum=ANY(i.indkey)
            WHERE i.indrelid=to_regclass(?) AND a.attname=?"
        }
        Dialect::MySql => {
            "SELECT CAST(COUNT(*) AS SIGNED) FROM information_schema.statistics
            WHERE table_schema=DATABASE() AND table_name=? AND column_name=?"
        }
    };
    let count: i64 = db::query_scalar(sql)
        .bind(table)
        .bind(column)
        .fetch_one(pool)
        .await?;
    assert_eq!(count, i64::from(indexed));
    Ok(())
}

async fn verify(pool: &Pool, indexed: bool, highest: i64) -> Result<i64> {
    let (id, title, seats): (i64, String, i64) = db::query_as(
        "SELECT e.id,e.title,e.seats FROM agenda_event e
         JOIN agenda_reservation r ON e.id=r.event_id",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!((title.as_str(), seats), ("Jazz", 50));
    assert!(matches!(
        db::query("DELETE FROM agenda_event WHERE id=?")
            .bind(id)
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    verify_index(pool, "agenda_event", "seats", indexed).await?;
    db::query("INSERT INTO agenda_event(title,room,seats) VALUES ('new',NULL,0)")
        .execute(pool)
        .await?;
    let next: i64 = db::query_scalar("SELECT MAX(id) FROM agenda_event")
        .fetch_one(pool)
        .await?;
    assert!(next > highest);
    db::query("DELETE FROM agenda_event WHERE id=?")
        .bind(next)
        .execute(pool)
        .await?;
    Ok(next)
}

async fn duplicate(pool: &Pool, m: &Migrations, cmd: &str) -> Result<()> {
    let Err(Error::Schema(message)) = pool.migrate(m, cmd).await else {
        panic!("expected preflight to reject duplicate keys for {cmd}")
    };
    assert!(
        message.contains("agenda_event") && message.contains("room") && message.contains("title"),
        "{message}"
    );
    assert!(!message.contains("Jazz"));
    Ok(())
}

async fn gate_comments(pool: &Pool) -> Result<Option<(String, String)>> {
    if pool.dialect() != Dialect::MySql {
        return Ok(None);
    }
    Ok(Some(
        db::query_as(
            "SELECT t.table_comment, s.index_comment
         FROM information_schema.tables t JOIN information_schema.statistics s
         ON s.table_schema=t.table_schema AND s.table_name=t.table_name
         WHERE t.table_schema=DATABASE() AND t.table_name='agenda_gate' AND s.column_name='seats'",
        )
        .fetch_one(pool)
        .await?,
    ))
}

// InnoDB can reprint seats >= -1 while installing the first index after
// CREATE TABLE. Undoing a later DROP must recover both original comments.
async fn initial_index(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    let indexed = copy(base).model::<InitialIndex>();
    indexed.make()?;
    pool.migrate(&indexed, "apply").await?;
    db::query("INSERT INTO agenda_gate(title,seats) VALUES ('Door',-1)")
        .execute(pool)
        .await?;
    let original = gate_comments(pool).await?;
    let bare = copy(base).model::<Gate>();
    bare.make()?;
    #[cfg(any(feature = "mysql", feature = "postgres"))]
    super::server::tests::interrupt_keys(pool, &bare, false).await?;
    pool.migrate(&bare, "apply").await?;
    verify_index(pool, "agenda_gate", "seats", false).await?;
    #[cfg(any(feature = "mysql", feature = "postgres"))]
    super::server::tests::interrupt_keys(pool, &bare, true).await?;
    pool.migrate(&bare, "revert").await?;
    verify_index(pool, "agenda_gate", "seats", true).await?;
    assert_eq!(original, gate_comments(pool).await?);
    pool.migrate(&bare, "apply").await?;
    // Reusing the very same index name in later v4 files must leave
    // the first DROP's backup intact until we undo that exact file.
    indexed.make()?;
    pool.migrate(&indexed, "apply").await?;
    let recreated = gate_comments(pool).await?;
    bare.make()?;
    pool.migrate(&bare, "apply").await?;
    pool.migrate(&bare, "revert").await?;
    assert_eq!(recreated, gate_comments(pool).await?);
    pool.migrate(&bare, "revert").await?;
    verify_index(pool, "agenda_gate", "seats", false).await?;
    pool.migrate(&bare, "revert").await?;
    assert_eq!(original, gate_comments(pool).await?);
    pool.migrate(&bare, "apply").await?;
    pool.migrate(&bare, "check").await?;
    verify_index(pool, "agenda_gate", "seats", false).await?;
    let seats: i64 = db::query_scalar("SELECT seats FROM agenda_gate")
        .fetch_one(pool)
        .await?;
    assert_eq!(seats, -1);
    Ok(bare)
}

pub(super) async fn exercise(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    let current = column::exercise(pool, base).await?;
    let base = &current;
    let old = with_events::<Event, Reservation>(base);
    old.make()?;
    pool.migrate(&old, "apply").await?;
    assert!(matches!(
        pool.migrate(&old, "revert").await,
        Err(Error::Schema(_))
    ));
    db::query(
        "INSERT INTO agenda_event(title,room,seats) VALUES
        ('Jazz','Hall',50),('Jazz','Hall',2),('Jazz',NULL,3),('Jazz',NULL,4),('old','unused',5)",
    )
    .execute(pool)
    .await?;
    let highest: i64 = db::query_scalar("SELECT MAX(id) FROM agenda_event")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM agenda_event WHERE id=?")
        .bind(highest)
        .execute(pool)
        .await?;
    db::query(
        "INSERT INTO agenda_reservation(event_id) SELECT id FROM agenda_event WHERE seats=50",
    )
    .execute(pool)
    .await?;

    let new = with_events::<Constrained, ByEvent>(base);
    let file = new.make()?.unwrap();
    let original = std::fs::read(&file)?;
    duplicate(pool, &new, "plan").await?;
    duplicate(pool, &new, "apply").await?;
    assert!(pool.migrate(&new, "status").await?.contains("pending"));
    let highest = verify(pool, false, highest).await?;
    db::query("UPDATE agenda_event SET title='Moved' WHERE seats=2")
        .execute(pool)
        .await?;
    pool.migrate(&new, "plan").await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::server::tests::interrupt_keys(pool, &new, false).await?;
    pool.migrate(&new, "apply").await?;
    pool.migrate(&new, "check").await?;
    let highest = verify(pool, true, highest).await?;
    let collision =
        || db::query("INSERT INTO agenda_event(title,room,seats) VALUES ('Jazz','Hall',1)");
    assert!(matches!(
        collision().execute(pool).await.map_err(Error::from),
        Err(Error::Duplicate)
    ));

    pool.migrate(&new, "plan-reverse").await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::server::tests::interrupt_keys(pool, &new, true).await?;
    pool.migrate(&new, "revert").await?;
    assert_eq!(std::fs::read(&file)?, original);
    assert!(pool.migrate(&new, "check").await.is_err());
    let highest = verify(pool, false, highest).await?;
    collision().execute(pool).await?;
    duplicate(pool, &new, "apply").await?;
    db::query("DELETE FROM agenda_event WHERE seats=1")
        .execute(pool)
        .await?;
    pool.migrate(&new, "apply").await?;

    let plan = new.constraints(pool.dialect())?;
    assert!(!plan.verified);
    assert_eq!(
        plan.engine_supports_partial_index,
        pool.dialect() != Dialect::MySql
    );
    assert!(plan.model_supports_partial_index);
    assert!(plan.models["agenda.Event"].conditional_unique.is_empty());
    let event = &plan.models["agenda.Event"];
    assert!(!event.unique.is_empty() && !event.indexes.is_empty());
    plan.verify(pool, &new).await?;

    // Remove just the UNIQUE constraint and then only the indexes. A real
    // duplicate blocks undo of the former until the user resolves it.
    let indexed = with_events::<Indexed, ByEvent>(base);
    indexed.make()?;
    pool.migrate(&indexed, "apply").await?;
    let highest = verify(pool, true, highest).await?;
    collision().execute(pool).await?;
    duplicate(pool, &indexed, "plan-reverse").await?;
    duplicate(pool, &indexed, "revert").await?;
    pool.migrate(&indexed, "check").await?;
    db::query("DELETE FROM agenda_event WHERE seats=1")
        .execute(pool)
        .await?;
    pool.migrate(&indexed, "revert").await?;
    assert!(matches!(
        collision().execute(pool).await.map_err(Error::from),
        Err(Error::Duplicate)
    ));
    pool.migrate(&indexed, "apply").await?;
    old.make()?;
    pool.migrate(&old, "apply").await?;
    let highest = verify(pool, false, highest).await?;
    pool.migrate(&old, "revert").await?;
    verify(pool, true, highest).await?;
    pool.migrate(&old, "apply").await?;
    pool.migrate(&old, "check").await?;

    let old = initial_index(pool, &old).await?;
    // Replay both the CREATE and the ALTER in one call, without any row
    // having been written. This also exercises empty InnoDB key counters.
    copy(&old).model::<Fresh>().make()?;
    let fresh = old.model::<FreshKeys>();
    fresh.make()?;
    pool.migrate(&fresh, "plan").await?;
    pool.migrate(&fresh, "apply").await?;
    pool.migrate(&fresh, "check").await?;
    let insert =
        || db::query("INSERT INTO agenda_fresh(title,room,seats) VALUES ('Jazz','Hall',3)");
    insert().execute(pool).await?;
    assert!(matches!(
        insert().execute(pool).await.map_err(Error::from),
        Err(Error::Duplicate)
    ));
    Ok(fresh)
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn existing_rows_and_empty_install_share_reversible_key_history() -> Result<()> {
    use sqlx::Connection;
    let dir = tempfile::tempdir()?;
    let db = db::Database::sqlite();
    std::fs::create_dir(dir.path().join(".local"))?;
    let pool = db.connect(dir.path(), 2, db::Open::Apply).await?;
    let base = Migrations::new(dir.path().join("migrations"));
    let m = exercise(&pool, &base).await?;
    pool.close().await;

    let mut fresh = sqlx::SqliteConnection::connect(":memory:").await?;
    m.plan(&mut fresh).await?;
    m.apply(&mut fresh).await?;
    m.check(&mut fresh).await?;
    sqlx::query("INSERT INTO agenda_fresh(title,room,seats) VALUES ('Jazz','Hall',10)")
        .execute(&mut fresh)
        .await?;
    assert!(matches!(
        sqlx::query("INSERT INTO agenda_fresh(title,room,seats) VALUES ('Jazz','Hall',11)")
            .execute(&mut fresh)
            .await
            .map_err(Error::from),
        Err(Error::Duplicate)
    ));
    // A failed rewrite must leave the old UNIQUE constraint and the
    // migration journal intact, including with live dependent objects.
    sqlx::query("CREATE VIEW event_report AS SELECT title FROM agenda_fresh")
        .execute(&mut fresh)
        .await?;
    assert!(m.revert(&mut fresh).await.is_err());
    m.check(&mut fresh).await?;
    let title: String = sqlx::query_scalar("SELECT title FROM event_report")
        .fetch_one(&mut fresh)
        .await?;
    assert_eq!(title, "Jazz");
    sqlx::query("DROP VIEW event_report")
        .execute(&mut fresh)
        .await?;
    m.revert(&mut fresh).await?;
    m.apply(&mut fresh).await?;
    m.check(&mut fresh).await
}

#[test]
fn upgrade_task_storage_before_adding_a_reversible_model_index() -> Result<()> {
    let root = tempfile::tempdir()?;
    let legacy = Migrations::new(root.path())
        .module("tasks", crate::tasks::SCHEMA)
        .model::<Event>();
    let first = legacy.make()?.unwrap();
    let previous = std::fs::read(&first)?;
    let current = || Migrations::new(root.path()).task_queue();
    let indexed = current().model::<Indexed>();
    assert!(
        matches!(indexed.check_history(), Err(Error::Schema(message)) if message.contains("tasks") && message.contains("v2"))
    );
    assert!(indexed.make().is_err());
    assert_eq!(std::fs::read_dir(root.path())?.count(), 1);

    current().model::<Event>().make()?.unwrap();
    indexed.make()?.unwrap();
    indexed.check_history()?;
    let history = indexed.history()?;
    assert!(!history.entries[1].0.reversible);
    assert!(history.entries[2].0.reversible);
    assert_eq!(std::fs::read(first)?, previous);
    Ok(())
}

#[test]
fn reject_mixed_or_tampered_reversible_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Migrations::new(dir.path());
    with_events::<Event, Reservation>(&base).make()?;
    let indexed = with_events::<Indexed, Reservation>(&base);
    assert!(matches!(
        copy(&indexed).model::<Fresh>().make(),
        Err(Error::Schema(_))
    ));
    let path = indexed.make()?.unwrap();
    let mut file: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    file["reversible"] = false.into();
    std::fs::write(&path, serde_json::to_vec(&file)?)?;
    assert!(matches!(indexed.make(), Err(Error::Schema(_))));
    file["reversible"] = true.into();
    file["version"] = 2.into();
    std::fs::write(&path, serde_json::to_vec(&file)?)?;
    assert!(matches!(indexed.make(), Err(Error::Schema(_))));
    Ok(())
}
