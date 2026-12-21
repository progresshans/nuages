//! A new UUID table can refer to an existing integer table and vice versa.
//! Neither direction changes the identity of an existing row.
pub(super) mod edits;

use super::{Migrations, Upgrade};
use crate::{
    Error, Result,
    data::{Key, Model, Ref, UuidKey, UuidRef},
};
use std::path::Path;
use tempfile::tempdir;

#[derive(Model)]
#[model(name = "tickets.Event", table = "uuid_event")]
struct Original {
    id: Key<Self>,
    title: String,
}

#[derive(Model)]
#[model(name = "tickets.Event", table = "uuid_event")]
struct Event {
    id: Key<Self>,
    title: String,
    #[column(on_delete = SetNull)]
    venue: Option<UuidRef<Venue>>,
}

#[derive(Model)]
#[model(name = "tickets.Venue", table = "uuid_venue")]
struct Venue {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    event: Ref<Event>,
    #[column(on_delete = SetNull)]
    parent: Option<UuidRef<Self>>,
}

#[derive(Model)]
#[model(name = "tickets.Organization", table = "uuid_org")]
struct Organization {
    id: UuidKey<Self>,
}

#[derive(Model)]
#[model(name = "tickets.Stage", table = "uuid_stage", scope = owner, unique(owner, code))]
struct Stage {
    id: UuidKey<Self>,
    #[column(on_delete = Restrict)]
    owner: UuidRef<Organization>,
    #[column(max_len = 732)]
    code: String,
}

#[derive(Model)]
#[model(name = "tickets.Pass", table = "uuid_pass", scope = org)]
struct Pass {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    org: UuidRef<Organization>,
    #[column(on_delete = Restrict)]
    stage: UuidRef<Stage>,
}

pub(super) fn original(path: &Path) -> Migrations {
    Migrations::new(path).model::<Original>()
}

pub(super) fn current(path: &Path) -> Migrations {
    Migrations::new(path)
        .model::<Event>()
        .model::<Venue>()
        .model::<Organization>()
        .model::<Stage>()
        .model::<Pass>()
}

#[test]
fn mismatched_registrations_and_primary_key_replacement_fail_before_writing() -> Result<()> {
    // The declaring Rust types are consistent. The project registered a
    // different version of the referenced table under the same physical name.
    #[derive(Model)]
    #[model(name = "tickets.Venue", table = "uuid_venue")]
    struct IntegerVenue {
        id: Key<Self>,
    }
    #[derive(Model)]
    #[model(name = "tickets.Event", table = "uuid_event")]
    struct UuidEvent {
        id: UuidKey<Self>,
        title: String,
    }
    let dir = tempdir()?;
    let empty = || Migrations::new(dir.path());
    for invalid in [
        empty().model::<Event>(),
        empty().model::<Event>().model::<IntegerVenue>(),
        empty().model::<UuidEvent>().model::<Venue>(),
        empty().model::<Event>().module(
            "accounts",
            "CREATE TABLE uuid_venue (id INTEGER PRIMARY KEY);",
        ),
        empty().model::<Stage>().module(
            "accounts",
            "CREATE TABLE uuid_org (id INTEGER PRIMARY KEY);",
        ),
    ] {
        assert!(matches!(invalid.make(), Err(Error::Schema(_))));
    }
    assert!(std::fs::read_dir(dir.path())?.next().is_none());
    let first = original(dir.path()).make()?.unwrap();
    let saved = std::fs::read(&first)?;
    assert!(matches!(
        empty().model::<UuidEvent>().make(),
        Err(Error::Schema(_))
    ));
    assert_eq!(std::fs::read(first)?, saved);
    assert!(original(dir.path()).make()?.is_none());
    Ok(())
}

#[test]
fn uuid_index_edits_are_distinct_from_column_rewrites() -> Result<()> {
    #[derive(Model)]
    #[model(name = "tickets.Organization", table = "uuid_org")]
    struct Named {
        id: UuidKey<Self>,
        #[column(max_len = 20)]
        title: String,
    }
    #[derive(Model)]
    #[model(name = "tickets.Organization", table = "uuid_org")]
    struct Wider {
        id: UuidKey<Self>,
        #[column(max_len = 40)]
        title: String,
    }
    #[derive(Model)]
    #[model(name = "tickets.Organization", table = "uuid_org", index(title))]
    struct Indexed {
        id: UuidKey<Self>,
        #[column(max_len = 20)]
        title: String,
    }
    let dir = tempdir()?;
    let initial = Migrations::new(dir.path()).model::<Named>();
    initial.make()?;
    let wide = Migrations::new(dir.path()).model::<Wider>();
    let indexed = Migrations::new(dir.path()).model::<Indexed>();
    assert!(indexed.make()?.is_some());
    assert!(indexed.make()?.is_none());
    // Changing an indexed column's rules requires dropping that key first.
    assert!(wide.make_with(&[Upgrade::widen::<Wider>("title")]).is_err());
    initial.make()?;
    assert!(
        wide.make_with(&[Upgrade::widen::<Wider>("title")])?
            .is_some()
    );
    assert!(wide.make()?.is_none());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn uuid_constraints_survive_a_nullable_addition_and_replay() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};

    let dir = tempdir()?;
    let old = original(dir.path());
    let first = old.make()?.unwrap();
    let bytes = std::fs::read(&first)?;
    let mut conn = SqliteConnection::connect("sqlite::memory:").await?;
    old.apply(&mut conn).await?;
    sqlx::query("INSERT INTO uuid_event(id,title) VALUES (9,'Jazz')")
        .execute(&mut conn)
        .await?;
    let next = current(dir.path());
    next.make()?;
    assert_eq!(std::fs::read(first)?, bytes);
    assert_eq!(next.apply(&mut conn).await?, 1);
    assert_eq!(next.apply(&mut conn).await?, 0);
    let existing: (String, Option<String>) =
        sqlx::query_as("SELECT title,venue_id FROM uuid_event WHERE id=9")
            .fetch_one(&mut conn)
            .await?;
    assert_eq!(existing, ("Jazz".into(), None));

    let a = "123e4567-e89b-42d3-a456-426614174000";
    let b = "123e4567-e89b-42d3-a456-426614174001";
    for bad in [
        a.to_uppercase(),
        a.replace('-', ""),
        a.replace('e', "g"),
        format!("{a}\0tail"),
    ] {
        assert!(
            sqlx::query("INSERT INTO uuid_org(id) VALUES (?)")
                .bind(bad)
                .execute(&mut conn)
                .await
                .is_err()
        );
    }
    sqlx::query("INSERT INTO uuid_org(id) VALUES (?), (?)")
        .bind(a)
        .bind(b)
        .execute(&mut conn)
        .await?;
    sqlx::query("INSERT INTO uuid_stage(id,owner_id,code) VALUES (?,?,'main')")
        .bind(b)
        .bind(a)
        .execute(&mut conn)
        .await?;
    let pass = "INSERT INTO uuid_pass(org_id,stage_id) VALUES (?,?)";
    assert!(
        sqlx::query(pass)
            .bind(b)
            .bind(b)
            .execute(&mut conn)
            .await
            .is_err()
    );
    sqlx::query(pass).bind(a).bind(b).execute(&mut conn).await?;

    sqlx::query("INSERT INTO uuid_venue(id,event_id,parent_id) VALUES (?,9,NULL),(?,9,?)")
        .bind(a)
        .bind(b)
        .bind(a)
        .execute(&mut conn)
        .await?;
    sqlx::query("UPDATE uuid_event SET venue_id=?")
        .bind(a)
        .execute(&mut conn)
        .await?;
    sqlx::query("DELETE FROM uuid_venue WHERE id=?")
        .bind(a)
        .execute(&mut conn)
        .await?;
    let refs: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT e.venue_id,v.parent_id FROM uuid_event e JOIN uuid_venue v ON e.id=v.event_id",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(refs, (None, None));
    let mut fresh = SqliteConnection::connect("sqlite::memory:").await?;
    next.apply(&mut fresh).await?;
    next.check(&mut fresh).await?;
    Ok(())
}
