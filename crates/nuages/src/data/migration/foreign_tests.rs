//! The same existing rows and migration files exercise all three engines.
mod reuse;
mod scoped;

use super::{Migrations, Upgrade};
use crate::{
    Error, Result,
    data::{Key, Model, OnDelete, Ref},
    db::{self, Dialect, Pool},
};

#[derive(Model)]
#[model(name = "live.Venue", table = "fk_venue")]
struct Venue {
    id: Key<Self>,
    seats: i64,
}

#[derive(Model)]
#[model(name = "live.Hall", table = "fk_hall")]
struct Hall {
    id: Key<Self>,
    seats: i64,
}

#[derive(Model)]
#[model(name = "live.Event", table = "fk_event", index(slot))]
struct MovedEvent {
    id: Key<Self>,
    slot: i64,
    #[column(on_delete=Restrict)]
    venue: Option<Ref<Hall>>,
}

#[derive(Model)]
#[model(name = "live.Event", table = "fk_event", index(slot))]
struct RawEvent {
    id: Key<Self>,
    slot: i64,
    venue_id: Option<i64>,
}

#[derive(Model)]
#[model(name = "live.Event", table = "fk_event", index(slot))]
struct Event {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    venue: Option<Ref<Venue>>,
    slot: i64,
}

#[derive(Model)]
#[model(name = "live.Pass", table = "fk_pass", index(event))]
struct IndexedPass {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    event: Ref<RawEvent>,
}

#[derive(Model)]
#[model(name = "live.Pass", table = "fk_pass")]
struct Pass {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    event: Ref<Event>,
}

#[derive(Model)]
#[model(name = "live.Pass", table = "fk_pass")]
struct RawPass {
    id: Key<Self>,
    event_id: i64,
}

fn history<E: Model, P: Model>(base: &Migrations) -> Migrations {
    Migrations {
        path: base.path.clone(),
        modules: base.modules.clone(),
        models: base.models.clone(),
    }
    .model::<Venue>()
    .model::<Hall>()
    .model::<E>()
    .model::<P>()
}

#[test]
fn foreign_edits_reject_other_changes_during_authoring_and_replay() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = Migrations::new(dir.path());
    let old = history::<RawEvent, IndexedPass>(&base);
    old.make()?;
    let new = history::<Event, IndexedPass>(&base);
    let edit = || Upgrade::foreign_key::<Event>("venue_id");
    assert!(new.make().is_err());
    assert!(
        new.make_with(&[Upgrade::foreign_key::<Event>("venue")])
            .is_err()
    );
    assert!(new.make_with(&[edit(), edit()]).is_err());
    assert!(history::<Event, Pass>(&base).make_with(&[edit()]).is_err());
    assert!(
        history::<RawEvent, RawPass>(&base)
            .make_with(&[Upgrade::foreign_key::<RawPass>("event_id")])
            .is_err()
    );
    let before = old.schema()?;
    let mut after = new.schema()?;
    let operations = super::upgrade::requested(&before, &mut after, &[edit()])?;
    assert!(super::upgrade::replay(&before, &after, &operations)?);
    let rejects = |change: fn(&mut super::schema::Column)| {
        let mut altered = after.clone();
        let table = altered.models.get_mut(Event::NAME).unwrap();
        change(
            table
                .columns
                .iter_mut()
                .find(|c| c.name == "venue_id")
                .unwrap(),
        );
        assert!(!matches!(
            super::upgrade::replay(&before, &altered, &operations),
            Ok(true)
        ));
    };
    rejects(|c| c.nullable = false);
    rejects(|c| c.unique = true);
    rejects(|c| c.min = Some(1));
    rejects(|c| c.on_delete = Some(OnDelete::Cascade));
    rejects(|c| c.target = Some("missing".into()));
    Ok(())
}

async fn advance_key(pool: &Pool, high: i64) -> Result<i64> {
    db::query("INSERT INTO fk_event(slot) VALUES (9)")
        .execute(pool)
        .await?;
    let next = db::query_scalar::<i64>("SELECT id FROM fk_event WHERE slot=9")
        .fetch_one(pool)
        .await?;
    assert!(next > high);
    db::query("DELETE FROM fk_event WHERE slot=9")
        .execute(pool)
        .await?;
    Ok(next)
}

async fn apply_edit(pool: &Pool, m: &Migrations) -> Result<()> {
    pool.migrate(m, "plan").await?;
    #[cfg(any(feature = "mysql", feature = "postgres"))]
    if pool.dialect() != Dialect::Sqlite {
        super::server::tests::interrupt_foreign(pool, m).await?;
    }
    pool.migrate(m, "apply").await?;
    pool.migrate(m, "check").await?;
    assert!(m.make()?.is_none());
    Ok(())
}

async fn retarget(pool: &Pool, base: &Migrations, linked: &Migrations, high: i64) -> Result<i64> {
    let moved = history::<MovedEvent, IndexedPass>(base);
    let edit = || Upgrade::foreign_key::<MovedEvent>("venue_id");
    assert!(linked.make_with(&[edit()]).is_err());
    assert!(moved.make().is_err());
    let path = moved.make_with(&[edit()])?.unwrap();
    let bytes = std::fs::read(&path)?;
    for command in ["plan", "apply"] {
        let Err(Error::Schema(message)) = pool.migrate(&moved, command).await else {
            panic!("missing replacement parent must stop {command}");
        };
        assert!(
            message.contains("fk_event.venue_id") && message.contains("fk_hall"),
            "{message}"
        );
    }
    assert!(pool.migrate(&moved, "status").await?.contains("pending"));
    assert!(matches!(
        db::query("DELETE FROM fk_venue")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    let insert = if pool.dialect() == Dialect::Postgres {
        "INSERT INTO fk_hall(id,seats) OVERRIDING SYSTEM VALUE SELECT id,30 FROM fk_venue"
    } else {
        "INSERT INTO fk_hall(id,seats) SELECT id,30 FROM fk_venue"
    };
    db::query(insert).execute(pool).await?;
    if pool.dialect() == Dialect::Sqlite {
        // Rebuilding fails after copying the rows. The old FK still applies.
        db::query("CREATE VIEW fk_move_report AS SELECT slot FROM fk_event")
            .execute(pool)
            .await?;
        assert!(pool.migrate(&moved, "apply").await.is_err());
        assert!(matches!(
            db::query("DELETE FROM fk_venue")
                .execute(pool)
                .await
                .map_err(Error::from),
            Err(Error::Constraint)
        ));
        db::query("DROP VIEW fk_move_report").execute(pool).await?;
    }
    apply_edit(pool, &moved).await?;
    assert_eq!(std::fs::read(&path)?, bytes);
    let rows: Vec<(i64, Option<i64>)> = db::query_as(
        "SELECT e.slot,h.seats FROM fk_event e LEFT JOIN fk_hall h ON e.venue_id=h.id ORDER BY e.slot"
    ).fetch_all(pool).await?;
    assert_eq!(rows, [(1, Some(30)), (2, None), (3, Some(30))]);
    for sql in ["DELETE FROM fk_hall", "DELETE FROM fk_event WHERE slot=1"] {
        assert!(matches!(
            db::query(sql).execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ));
    }
    // Only the new parent should constrain the column.
    let extra = if pool.dialect() == Dialect::Postgres {
        "INSERT INTO fk_hall(id,seats) OVERRIDING SYSTEM VALUE VALUES (987654,40)"
    } else {
        "INSERT INTO fk_hall(id,seats) VALUES (987654,40)"
    };
    db::query(extra).execute(pool).await?;
    db::query("UPDATE fk_event SET venue_id=(SELECT id FROM fk_hall WHERE seats=40) WHERE slot=2")
        .execute(pool)
        .await?;
    db::query("UPDATE fk_event SET venue_id=NULL WHERE slot=2")
        .execute(pool)
        .await?;
    let high = advance_key(pool, high).await?;
    // A later replacement and DROP must find the most recent constraint
    // symbol, even though MySQL kept its original index throughout.
    linked.make_with(&[Upgrade::foreign_key::<Event>("venue_id")])?;
    pool.migrate(linked, "apply").await?;
    db::query("DELETE FROM fk_hall").execute(pool).await?;
    advance_key(pool, high).await
}

pub(super) async fn exercise(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    let raw = history::<RawEvent, IndexedPass>(base);
    raw.make()?;
    pool.migrate(&raw, "apply").await?;
    for sql in [
        "INSERT INTO fk_venue(seats) VALUES (20)",
        "INSERT INTO fk_event(slot,venue_id) SELECT 1,id FROM fk_venue",
        "INSERT INTO fk_event(slot,venue_id) VALUES (2,NULL),(3,987654)",
        "INSERT INTO fk_pass(event_id) SELECT id FROM fk_event WHERE slot=1",
    ] {
        db::query(sql).execute(pool).await?;
    }
    let high = advance_key(pool, 0).await?;
    let linked = history::<Event, IndexedPass>(base);
    linked.make_with(&[Upgrade::foreign_key::<Event>("venue_id")])?;
    for command in ["plan", "apply"] {
        let Err(Error::Schema(message)) = pool.migrate(&linked, command).await else {
            panic!("expected an orphan diagnostic for {command}");
        };
        assert!(
            message.contains("fk_event.venue_id") && message.contains("fk_venue"),
            "{message}"
        );
        assert!(!message.contains("987654"));
    }
    assert!(pool.migrate(&linked, "status").await?.contains("pending"));
    let saved: i64 = db::query_scalar("SELECT venue_id FROM fk_event WHERE slot=3")
        .fetch_one(pool)
        .await?;
    assert_eq!(saved, 987654);
    db::query("UPDATE fk_event SET venue_id=(SELECT id FROM fk_venue) WHERE slot=3")
        .execute(pool)
        .await?;

    if pool.dialect() == Dialect::Sqlite {
        // Fail during table replacement, after the orphan preflight passed.
        db::query("CREATE VIEW fk_report AS SELECT slot FROM fk_event")
            .execute(pool)
            .await?;
        assert!(pool.migrate(&linked, "apply").await.is_err());
        let count: i64 = db::query_scalar("SELECT COUNT(*) FROM fk_report")
            .fetch_one(pool)
            .await?;
        assert_eq!(count, 3);
        db::query("DROP VIEW fk_report").execute(pool).await?;
    }
    apply_edit(pool, &linked).await?;
    let found: Vec<(i64, Option<i64>)> = db::query_as(
        "SELECT e.slot,v.seats FROM fk_event e LEFT JOIN fk_venue v ON e.venue_id=v.id ORDER BY e.slot"
    ).fetch_all(pool).await?;
    assert_eq!(found, [(1, Some(20)), (2, None), (3, Some(20))]);
    for sql in [
        "DELETE FROM fk_venue",
        "UPDATE fk_event SET venue_id=987654 WHERE slot=2",
        "DELETE FROM fk_event WHERE slot=1",
    ] {
        assert!(
            matches!(
                db::query(sql).execute(pool).await.map_err(Error::from),
                Err(Error::Constraint)
            ),
            "{sql}"
        );
    }
    let high = advance_key(pool, high).await?;

    let high = retarget(pool, base, &linked, high).await?;

    // v4 can rename a supporting index. The original MySQL FK constraint
    // still has its old name when the relationship is removed later.
    let unindexed = history::<Event, Pass>(base);
    unindexed.make()?;
    pool.migrate(&unindexed, "apply").await?;
    let without_venue = history::<RawEvent, Pass>(base);
    without_venue.make_with(&[Upgrade::foreign_key::<RawEvent>("venue_id")])?;
    apply_edit(pool, &without_venue).await?;
    let parent: i64 = db::query_scalar("SELECT id FROM fk_venue")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM fk_venue").execute(pool).await?;
    let kept: i64 = db::query_scalar(
        "SELECT e.venue_id FROM fk_event e JOIN fk_pass p ON p.event_id=e.id WHERE e.slot=1",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(kept, parent);
    advance_key(pool, high).await?;

    let without_event = history::<RawEvent, RawPass>(base);
    without_event.make_with(&[Upgrade::foreign_key::<RawPass>("event_id")])?;
    apply_edit(pool, &without_event).await?;
    db::query("DELETE FROM fk_event WHERE slot=1")
        .execute(pool)
        .await?;
    db::query("UPDATE fk_pass SET event_id=-1")
        .execute(pool)
        .await?;
    assert!(
        db::query("UPDATE fk_pass SET event_id=NULL")
            .execute(pool)
            .await
            .is_err()
    );
    // Reintroducing the required FK after removing the original supporting
    // index must install a fresh constraint and leave other columns alone.
    db::query("UPDATE fk_pass SET event_id=(SELECT id FROM fk_event WHERE slot=2)")
        .execute(pool)
        .await?;
    without_venue.make_with(&[Upgrade::foreign_key::<Pass>("event_id")])?;
    pool.migrate(&without_venue, "apply").await?;
    pool.migrate(&without_venue, "apply").await?;
    assert!(matches!(
        db::query("DELETE FROM fk_event WHERE slot=2")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    let current = scoped::exercise(pool, &without_venue).await?;
    reuse::exercise(pool, &current).await
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn existing_integers_gain_and_lose_references_without_rekeying() -> Result<()> {
    use sqlx::Connection;
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 2, db::Open::Apply)
        .await?;
    let migrations = exercise(&pool, &Migrations::new(dir.path().join("migrations"))).await?;
    pool.close().await;
    let mut fresh = sqlx::SqliteConnection::connect(":memory:").await?;
    migrations.apply(&mut fresh).await?;
    migrations.check(&mut fresh).await?;
    sqlx::query("INSERT INTO fk_event(slot,venue_id) VALUES (1,-1)")
        .execute(&mut fresh)
        .await?;
    assert!(matches!(
        sqlx::query("INSERT INTO fk_pass(event_id) VALUES (-1)")
            .execute(&mut fresh)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    Ok(())
}
