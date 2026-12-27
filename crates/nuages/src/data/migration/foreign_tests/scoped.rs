//! An existing numeric id may name a real row in the wrong organization.
//! Test a nullable relationship with an explicit index, then a required
//! one with a dedicated InnoDB index. The scope and child key kinds differ.
use super::{Migrations, Upgrade, apply_edit};
use crate::{
    Error, Result,
    data::{Key, Kind, Model, OnDelete, Ref, Revision, UuidKey, UuidRef},
    db::{self, Dialect, Pool},
};

#[derive(Model)]
#[model(name = "sales.Company", table = "sf_company")]
struct Company {
    id: Key<Self>,
    location: i64,
}

#[derive(Model)]
#[model(name="sales.Venue",table="sf_venue",scope=owner)]
struct Venue {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    owner: Ref<Company>,
}

macro_rules! event {
    ($name:ident, [$($index:meta)?], $($field:tt)*) => {
        #[derive(Model)]
        #[model(name="sales.Event",table="sf_event",scope=agency $(,$index)?)]
        struct $name {
            id: UuidKey<Self>,
            #[column(on_delete=Restrict)]
            agency: Ref<Company>,
            version: Revision,
            $($field)*
        }
    };
}
event!(Raw, [index(agency,venue_id)], venue_id: Option<i64>);
event!(Linked, [index(agency,venue)], #[column(on_delete=Restrict)] venue: Option<Ref<Venue>>);
event!(Unindexed, [], #[column(on_delete=Restrict)] venue: Option<Ref<Venue>>);
event!(Detached, [], venue_id: Option<i64>);

#[derive(Model)]
#[model(name="sales.Ticket",table="sf_ticket",scope=tenant)]
struct Ticket {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    tenant: Ref<Company>,
    #[column(on_delete=Restrict)]
    event: UuidRef<Raw>,
}

#[derive(Model)]
#[model(name="sales.Archive",table="sf_archive",scope=owner)]
struct Archive {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    owner: Ref<Company>,
}

#[derive(Model)]
#[model(name="sales.Ticket",table="sf_ticket",scope=tenant)]
struct ArchivedTicket {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    tenant: Ref<Company>,
    #[column(on_delete=Restrict)]
    event: UuidRef<Archive>,
}

#[derive(Model)]
#[model(name = "rooms.Workspace", table = "sf_workspace")]
struct Workspace {
    id: UuidKey<Self>,
}

#[derive(Model)]
#[model(name="rooms.Room",table="sf_room",scope=space)]
struct Room {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    space: UuidRef<Workspace>,
}

#[derive(Model)]
#[model(name="rooms.Booking",table="sf_booking",scope=team)]
struct Imported {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    team: UuidRef<Workspace>,
    room_id: i64,
}

#[derive(Model)]
#[model(name="rooms.Booking",table="sf_booking",scope=team)]
struct Booking {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    team: UuidRef<Workspace>,
    #[column(on_delete=Restrict)]
    room: Ref<Room>,
}

const EVENT: &str = "035c7f56-9619-49a1-95b0-4fc776fefbe3";
const OTHER: &str = "1d7f843c-e510-4829-bd99-c841ec6df935";
const ALPHA: &str = "53ea73af-b19f-4ef7-a22a-15bcf24303e4";
const BETA: &str = "43c7d5fa-8997-43b5-a2ae-415c7d71c892";

fn history<E: Model, B: Model>(base: &Migrations) -> Migrations {
    with_ticket::<E, B, Ticket>(base)
}

fn with_ticket<E: Model, B: Model, T: Model>(base: &Migrations) -> Migrations {
    base.clone()
        .model::<Company>()
        .model::<Venue>()
        .model::<E>()
        .model::<T>()
        .model::<Archive>()
        .model::<Workspace>()
        .model::<Room>()
        .model::<B>()
}

#[test]
fn replay_rejects_scope_changes_and_incompatible_targets() -> Result<()> {
    use super::super::upgrade;
    let root = tempfile::tempdir()?;
    let base = Migrations::new(root.path());
    let raw = history::<Raw, Imported>(&base).schema()?;
    let mut after = history::<Linked, Imported>(&base).schema()?;
    let edits = upgrade::requested(
        &raw,
        &mut after,
        &[Upgrade::foreign_key::<Linked>("venue_id")],
    )?;
    assert!(upgrade::replay(&raw, &after, &edits)?);
    // The room has an integer primary key too, but a different scope root.
    for target in ["sf_room", "sf_company", "sf_workspace"] {
        let mut tampered = after.clone();
        let table = tampered.models.get_mut(Linked::NAME).unwrap();
        let field = table
            .columns
            .iter_mut()
            .find(|c| c.name == "venue_id")
            .unwrap();
        field.target = Some(target.into());
        assert!(!matches!(
            upgrade::replay(&raw, &tampered, &edits),
            Ok(true)
        ));
    }
    after.models.get_mut(Linked::NAME).unwrap().scope = None;
    assert!(!matches!(upgrade::replay(&raw, &after, &edits), Ok(true)));
    Ok(())
}

#[test]
fn replay_rejects_retargeting_to_a_new_key_kind_scope_or_rule() -> Result<()> {
    use super::super::upgrade;
    let root = tempfile::tempdir()?;
    let base = Migrations::new(root.path());
    let before = history::<Detached, Booking>(&base).schema()?;
    let mut after = with_ticket::<Detached, Booking, ArchivedTicket>(&base).schema()?;
    let edits = upgrade::requested(
        &before,
        &mut after,
        &[Upgrade::foreign_key::<ArchivedTicket>("event_id")],
    )?;
    assert!(upgrade::replay(&before, &after, &edits)?);
    for (target, kind, nullable) in [
        ("sf_archive", Kind::UuidRef, true),
        ("sf_venue", Kind::Ref, false),
        ("sf_workspace", Kind::UuidRef, false),
        ("sf_event", Kind::UuidRef, false),
    ] {
        let mut altered = after.clone();
        let table = altered.models.get_mut(Ticket::NAME).unwrap();
        let field = table
            .columns
            .iter_mut()
            .find(|c| c.name == "event_id")
            .unwrap();
        field.target = Some(target.into());
        field.kind = kind;
        field.nullable = nullable;
        assert!(!matches!(
            upgrade::replay(&before, &altered, &edits),
            Ok(true)
        ));
    }
    let table = after.models.get_mut(Ticket::NAME).unwrap();
    let field = table
        .columns
        .iter_mut()
        .find(|c| c.name == "event_id")
        .unwrap();
    field.on_delete = Some(OnDelete::Cascade);
    assert!(!matches!(
        upgrade::replay(&before, &after, &edits),
        Ok(true)
    ));
    Ok(())
}

async fn reject_cross_scope(
    pool: &Pool,
    history: &Migrations,
    field: &str,
    id: &str,
) -> Result<()> {
    for command in ["plan", "apply"] {
        let Err(Error::Schema(reason)) = pool.migrate(history, command).await else {
            panic!("expected a cross-organization reference to fail");
        };
        assert!(reason.contains(field) && reason.contains(id), "{reason}");
        assert!(!reason.contains(ALPHA) && !reason.contains(BETA));
    }
    assert!(pool.migrate(history, "status").await?.contains("pending"));
    Ok(())
}

async fn index_columns(pool: &Pool, history: &Migrations) -> Result<Vec<String>> {
    let schema = history.schema()?;
    let table = &schema.models[Raw::NAME];
    let name = table.index_name(&table.indexes[0]);
    let sql = match pool.dialect() {
        Dialect::Sqlite => "SELECT name FROM pragma_index_info(?) ORDER BY seqno",
        Dialect::Postgres => "SELECT pg_get_indexdef(i.indexrelid, n, true)
            FROM pg_index i CROSS JOIN LATERAL generate_series(1,i.indnkeyatts) n
            WHERE i.indexrelid=to_regclass(?) ORDER BY n",
        Dialect::MySql => "SELECT column_name FROM information_schema.statistics
            WHERE table_schema=DATABASE() AND table_name='sf_event' AND index_name=? ORDER BY seq_in_index",
    };
    Ok(db::query_scalar(sql).bind(name).fetch_all(pool).await?)
}

// After detaching the FK, the index is an ordinary model index. Dropping
// and restoring it must recover the entire predecessor catalog, including
// its original InnoDB comment, even across a lost DDL acknowledgment.
async fn drop_and_restore(pool: &Pool, indexed: &Migrations, bare: &Migrations) -> Result<()> {
    let file = bare.make()?.unwrap();
    let bytes = std::fs::read(&file)?;
    assert_eq!(
        index_columns(pool, indexed).await?,
        ["agency_id", "venue_id"]
    );
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, bare, false).await?;
    pool.migrate(bare, "apply").await?;
    assert!(index_columns(pool, indexed).await?.is_empty());
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    super::super::server::tests::interrupt_keys(pool, bare, true).await?;
    pool.migrate(bare, "revert").await?;
    assert_eq!(
        index_columns(pool, indexed).await?,
        ["agency_id", "venue_id"]
    );
    assert_eq!(bytes, std::fs::read(file)?);
    pool.migrate(bare, "apply").await?;
    pool.migrate(bare, "check").await?;
    Ok(())
}

async fn events(pool: &Pool, base: &Migrations) -> Result<()> {
    let original = history::<Raw, Imported>(base);
    let detached = history::<Detached, Imported>(base);
    // The index and composite FK were installed together on a new table.
    history::<Linked, Imported>(base).make()?;
    original.make_with(&[Upgrade::foreign_key::<Raw>("venue_id")])?;
    // Replay creation and both edits in one call with no rows present.
    history::<Raw, Booking>(base).make_with(&[Upgrade::foreign_key::<Booking>("room_id")])?;
    original.make_with(&[Upgrade::foreign_key::<Imported>("room_id")])?;
    pool.migrate(&original, "apply").await?;
    db::query("INSERT INTO sf_company(location) VALUES (1),(2)")
        .execute(pool)
        .await?;
    db::query("INSERT INTO sf_venue(owner_id) SELECT id FROM sf_company")
        .execute(pool)
        .await?;
    let venues: Vec<(i64, i64)> = db::query_as(
        "SELECT c.id,v.id FROM sf_company c JOIN sf_venue v ON c.id=v.owner_id ORDER BY c.location",
    )
    .fetch_all(pool)
    .await?;
    let (agency, venue) = venues[0];
    let (other, wrong) = venues[1];
    db::query("INSERT INTO sf_event(id,agency_id,venue_id,version) VALUES (?,?,?,7),(?,?,NULL,3)")
        .bind(EVENT)
        .bind(agency)
        .bind(wrong)
        .bind(OTHER)
        .bind(other)
        .execute(pool)
        .await?;
    db::query("INSERT INTO sf_ticket(tenant_id,event_id) VALUES (?,?)")
        .bind(agency)
        .bind(EVENT)
        .execute(pool)
        .await?;
    drop_and_restore(pool, &original, &detached).await?;
    original.make()?;
    pool.migrate(&original, "apply").await?;

    let linked = history::<Linked, Imported>(base);
    let link = || Upgrade::foreign_key::<Linked>("venue_id");
    assert!(linked.make().is_err());
    let file = linked.make_with(&[link()])?.unwrap();
    let bytes = std::fs::read(&file)?;
    reject_cross_scope(pool, &linked, "sf_event.venue_id", EVENT).await?;
    let saved: i64 = db::query_scalar("SELECT venue_id FROM sf_event WHERE id=?")
        .bind(EVENT)
        .fetch_one(pool)
        .await?;
    assert_eq!(saved, wrong);
    let change = |id: i64| {
        db::query("UPDATE sf_event SET venue_id=? WHERE id=?")
            .bind(id)
            .bind(EVENT)
    };
    change(venue).execute(pool).await?;
    apply_edit(pool, &linked).await?;
    assert_eq!(std::fs::read(file)?, bytes);
    assert_eq!(
        index_columns(pool, &linked).await?,
        ["agency_id", "venue_id"]
    );
    for stmt in [
        change(wrong),
        db::query("DELETE FROM sf_venue WHERE id=?").bind(venue),
        db::query("DELETE FROM sf_event WHERE id=?").bind(EVENT),
    ] {
        assert!(matches!(
            stmt.execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ));
    }
    let empty: Option<i64> = db::query_scalar("SELECT venue_id FROM sf_event WHERE id=?")
        .bind(OTHER)
        .fetch_one(pool)
        .await?;
    assert!(empty.is_none());

    original.make_with(&[Upgrade::foreign_key::<Raw>("venue_id")])?;
    apply_edit(pool, &original).await?;
    assert_eq!(
        index_columns(pool, &original).await?,
        ["agency_id", "venue_id"]
    );
    change(wrong).execute(pool).await?;
    change(venue).execute(pool).await?;

    // Removing the explicit index in v4 renames the InnoDB support index.
    // The FK still carries the name it acquired when reusing the index.
    linked.make_with(&[link()])?;
    let implicit = history::<Unindexed, Imported>(base);
    implicit.make()?;
    pool.migrate(&implicit, "apply").await?;
    detached.make_with(&[Upgrade::foreign_key::<Detached>("venue_id")])?;
    apply_edit(pool, &detached).await?;
    // A v3 FK can also introduce an implicit index. v4 then renames
    // that index without changing its comment. Keep it when detaching.
    implicit.make_with(&[Upgrade::foreign_key::<Unindexed>("venue_id")])?;
    linked.make()?;
    original.make_with(&[Upgrade::foreign_key::<Raw>("venue_id")])?;
    pool.migrate(&original, "apply").await?;
    drop_and_restore(pool, &original, &detached).await?;
    let row: (i64, i64, i64) = db::query_as(
        "SELECT e.agency_id,e.venue_id,e.version FROM sf_event e JOIN sf_ticket t
         ON e.id=t.event_id AND e.agency_id=t.tenant_id WHERE e.id=?",
    )
    .bind(EVENT)
    .fetch_one(pool)
    .await?;
    assert_eq!(row, (agency, venue, 7));
    assert!(matches!(
        db::query("UPDATE sf_event SET agency_id=-1 WHERE id=?")
            .bind(OTHER)
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    Ok(())
}

pub(super) async fn exercise(pool: &Pool, base: &Migrations) -> Result<Migrations> {
    events(pool, base).await?;
    for id in [ALPHA, BETA] {
        db::query("INSERT INTO sf_workspace(id) VALUES (?)")
            .bind(id)
            .execute(pool)
            .await?;
        db::query("INSERT INTO sf_room(space_id) VALUES (?)")
            .bind(id)
            .execute(pool)
            .await?;
    }
    let room =
        |team: &str| db::query_scalar::<i64>("SELECT id FROM sf_room WHERE space_id=?").bind(team);
    let local = room(ALPHA).fetch_one(pool).await?;
    let other = room(BETA).fetch_one(pool).await?;
    db::query("INSERT INTO sf_booking(team_id,room_id) VALUES (?,?),(?,?)")
        .bind(ALPHA)
        .bind(other)
        .bind(BETA)
        .bind(other)
        .execute(pool)
        .await?;
    let id: i64 = db::query_scalar("SELECT id FROM sf_booking WHERE team_id=?")
        .bind(ALPHA)
        .fetch_one(pool)
        .await?;
    let high: i64 = db::query_scalar("SELECT MAX(id) FROM sf_booking")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM sf_booking WHERE id=?")
        .bind(high)
        .execute(pool)
        .await?;
    let linked = history::<Detached, Booking>(base);
    let link = || Upgrade::foreign_key::<Booking>("room_id");
    linked.make_with(&[link()])?;
    reject_cross_scope(pool, &linked, "sf_booking.room_id", &id.to_string()).await?;
    db::query("UPDATE sf_booking SET room_id=?")
        .bind(local)
        .execute(pool)
        .await?;
    apply_edit(pool, &linked).await?;
    for stmt in [
        db::query("UPDATE sf_booking SET team_id=?").bind(BETA),
        db::query("UPDATE sf_booking SET room_id=?").bind(other),
        db::query("DELETE FROM sf_room WHERE id=?").bind(local),
    ] {
        assert!(matches!(
            stmt.execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ));
    }
    let raw = history::<Detached, Imported>(base);
    raw.make_with(&[Upgrade::foreign_key::<Imported>("room_id")])?;
    apply_edit(pool, &raw).await?;
    let row: (i64, String, i64) = db::query_as("SELECT id,team_id,room_id FROM sf_booking")
        .fetch_one(pool)
        .await?;
    assert_eq!((row.0, row.1.as_str(), row.2), (id, ALPHA, local));
    db::query("UPDATE sf_booking SET room_id=?")
        .bind(other)
        .execute(pool)
        .await?;
    assert!(
        db::query("UPDATE sf_booking SET room_id=NULL")
            .execute(pool)
            .await
            .is_err()
    );
    db::query("UPDATE sf_booking SET room_id=?")
        .bind(local)
        .execute(pool)
        .await?;
    linked.make_with(&[link()])?;
    pool.migrate(&linked, "apply").await?;
    pool.migrate(&linked, "check").await?;
    db::query("INSERT INTO sf_booking(team_id,room_id) VALUES (?,?)")
        .bind(BETA)
        .bind(other)
        .execute(pool)
        .await?;
    let next: i64 = db::query_scalar("SELECT MAX(id) FROM sf_booking")
        .fetch_one(pool)
        .await?;
    assert!(next > high);
    // Retarget the ticket's UUID FK to a table whose scope column uses
    // a different physical name. A matching UUID under another tenant
    // must fail before changing the old relationship.
    let archived = with_ticket::<Detached, Booking, ArchivedTicket>(base);
    archived.make_with(&[Upgrade::foreign_key::<ArchivedTicket>("event_id")])?;
    let ticket: i64 = db::query_scalar("SELECT id FROM sf_ticket")
        .fetch_one(pool)
        .await?;
    db::query("INSERT INTO sf_archive(id,owner_id) SELECT ?,agency_id FROM sf_event WHERE id=?")
        .bind(EVENT)
        .bind(OTHER)
        .execute(pool)
        .await?;
    reject_cross_scope(pool, &archived, "sf_ticket.event_id", &ticket.to_string()).await?;
    db::query("UPDATE sf_archive SET owner_id=(SELECT tenant_id FROM sf_ticket)")
        .execute(pool)
        .await?;
    apply_edit(pool, &archived).await?;
    assert!(matches!(
        db::query("DELETE FROM sf_archive")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    db::query("DELETE FROM sf_event WHERE id=?")
        .bind(EVENT)
        .execute(pool)
        .await?;
    let saved: String = db::query_scalar("SELECT event_id FROM sf_ticket WHERE id=?")
        .bind(ticket)
        .fetch_one(pool)
        .await?;
    assert_eq!(saved, EVENT);
    // A retargeted, scoped reference joins the new model's actual scope
    // column even when the child uses a different physical name.
    let impact = serde_json::to_value(
        archived
            .delete_impact(pool, "sales.Archive", EVENT.parse()?)
            .await?,
    )?;
    let ticket = impact["references"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["child"] == "sales.Ticket")
        .unwrap();
    assert_eq!(ticket["direct_rows"], 1);
    assert_eq!(
        ticket["scope_columns"],
        serde_json::json!(["tenant_id", "owner_id"])
    );
    Ok(archived)
}
