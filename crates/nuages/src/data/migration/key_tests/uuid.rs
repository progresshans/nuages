//! The schema here has no integer keys. Exercise a scoped UUID reference,
//! including the index InnoDB uses to maintain the foreign key.
use super::{Migrations, copy};
use crate::{
    Error, Result,
    data::{Model, UuidKey, UuidRef},
    db::{self, Pool},
};

#[derive(Model)]
#[model(name = "booking.Team", table = "uk_team")]
struct Team {
    id: UuidKey<Self>,
    priority: i64,
}

#[derive(Model)]
#[model(name = "booking.Team", table = "uk_team", index(priority))]
struct TeamIndex {
    id: UuidKey<Self>,
    priority: i64,
}

#[derive(Model)]
#[model(name="booking.Hold", table="uk_hold",scope=owner)]
struct Hold {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    owner: UuidRef<Team>,
    #[column(max_len = 48)]
    seat: Option<String>,
}

#[derive(Model)]
#[model(name="booking.Hold", table="uk_hold",scope=owner,index(owner),unique(owner,seat))]
struct OnePerSeat {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    owner: UuidRef<Team>,
    #[column(max_len = 48)]
    seat: Option<String>,
}

#[derive(Model)]
#[model(name="booking.Ticket",table="uk_ticket",scope=team)]
struct Ticket {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    team: UuidRef<Team>,
    #[column(on_delete=Restrict)]
    hold: UuidRef<Hold>,
}

const TEAM: &str = "9b1ba166-e374-4660-912d-26b081fd12f9";
const FIRST: &str = "00000000-0000-4001-a03e-88c686c49e82";
const SECOND: &str = "ffffffff-ffaf-4f23-b4ba-ab1d34e59a20";
const TICKET: &str = "bbe36f97-906d-47e2-9687-a944db540d16";

async fn conflicts(pool: &Pool, history: &Migrations, command: &str) -> Result<()> {
    let Err(Error::Schema(reason)) = pool.migrate(history, command).await else {
        panic!("expected a duplicate seat");
    };
    assert!(
        reason.contains(FIRST) && reason.contains(SECOND),
        "{reason}"
    );
    assert!(!reason.contains("balcony") && !reason.contains(TEAM));
    Ok(())
}

async fn check_storage(pool: &Pool, indexed: bool) -> Result<()> {
    super::verify_index(pool, "uk_team", "priority", indexed).await?;
    let (owner, hold): (String, String) = db::query_as(
        "SELECT h.owner_id,h.id FROM uk_hold h JOIN uk_ticket t
         ON h.owner_id=t.team_id AND t.hold_id=h.id WHERE t.id=?",
    )
    .bind(TICKET)
    .fetch_one(pool)
    .await?;
    assert_eq!((owner.as_str(), hold.as_str()), (TEAM, FIRST));
    for stmt in [
        db::query("DELETE FROM uk_team WHERE id=?").bind(TEAM),
        db::query("DELETE FROM uk_hold WHERE id=?").bind(FIRST),
        db::query("UPDATE uk_ticket SET hold_id=? WHERE id=?")
            .bind(TEAM)
            .bind(TICKET),
    ] {
        assert!(matches!(
            stmt.execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ));
    }
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &Migrations,
) -> Result<Migrations> {
    let original = copy(base).model::<Team>().model::<Hold>().model::<Ticket>();
    let indexed = copy(base)
        .model::<TeamIndex>()
        .model::<OnePerSeat>()
        .model::<Ticket>();
    original.make()?;
    pool.migrate(&original, "apply").await?;
    db::query("INSERT INTO uk_team(id,priority) VALUES (?,1)")
        .bind(TEAM)
        .execute(pool)
        .await?;
    for id in [FIRST, SECOND] {
        db::query("INSERT INTO uk_hold(id,owner_id,seat) VALUES (?,?,'balcony')")
            .bind(id)
            .bind(TEAM)
            .execute(pool)
            .await?;
    }
    db::query("INSERT INTO uk_ticket(id,team_id,hold_id) VALUES (?,?,?)")
        .bind(TICKET)
        .bind(TEAM)
        .bind(FIRST)
        .execute(pool)
        .await?;
    let change = |seat: Option<&str>| {
        db::query("UPDATE uk_hold SET seat=? WHERE id=?")
            .bind(seat)
            .bind(SECOND)
    };

    let path = indexed.make()?.unwrap();
    let source = std::fs::read(&path)?;
    conflicts(pool, &indexed, "plan").await?;
    conflicts(pool, &indexed, "apply").await?;
    change(None).execute(pool).await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, &indexed, false).await?;
    pool.migrate(&indexed, "apply").await?;
    pool.migrate(&indexed, "check").await?;
    assert!(matches!(
        change(Some("balcony"))
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Duplicate)
    ));
    check_storage(pool, true).await?;

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, &indexed, true).await?;
    pool.migrate(&indexed, "revert").await?;
    assert_eq!(std::fs::read(&path)?, source);
    check_storage(pool, false).await?;
    change(Some("balcony")).execute(pool).await?;
    conflicts(pool, &indexed, "apply").await?;
    change(Some("stalls")).execute(pool).await?;
    pool.migrate(&indexed, "apply").await?;

    // Removing the declarations is reversible too, provided later data
    // still satisfies the previous unique constraint.
    original.make()?;
    pool.migrate(&original, "apply").await?;
    change(Some("balcony")).execute(pool).await?;
    conflicts(pool, &original, "plan-reverse").await?;
    conflicts(pool, &original, "revert").await?;
    change(None).execute(pool).await?;
    pool.migrate(&original, "revert").await?;
    assert!(matches!(
        change(Some("balcony"))
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Duplicate)
    ));
    pool.migrate(&original, "apply").await?;
    pool.migrate(&original, "check").await?;
    check_storage(pool, false).await?;
    Ok(original)
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn uuid_only_catalog_supports_key_edits_and_replay() -> Result<()> {
    use sqlx::Connection;
    let root = tempfile::tempdir()?;
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(root.path().join("test.sqlite"))
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = Pool::from(sqlx::SqlitePool::connect_with(options).await?);
    let base = Migrations::new(root.path().join("migrations"));
    let current = exercise(&pool, &base).await?;
    pool.close().await;

    let mut empty = sqlx::SqliteConnection::connect("sqlite::memory:").await?;
    current.apply(&mut empty).await?;
    current.check(&mut empty).await?;
    current.revert(&mut empty).await?;
    current.apply(&mut empty).await?;
    current.check(&mut empty).await
}
