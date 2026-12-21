//! Each branch owns its original file sequence. Test the registered models
//! both on an already deployed local chain and on a fresh installation.
use super::{Migrations, TempDir, files, reject};
use crate::{
    Result,
    data::{Key, Model},
};
use std::fs;

macro_rules! room {
    ($name:ident, [$($rule:meta),*], $($fields:tt)*) => {
        #[derive(Model)]
        #[model(name = "events.Room", table = "merge_room" $(, $rule)*)]
        struct $name {
            id: Key<Self>,
            section: i64,
            capacity: i64,
            remaining: i64,
            $($fields)*
        }
    };
}

room!(Plain, [], code: i64);
room!(Notes, [], code: i64, note: Option<String>);
room!(ByCapacity, [index(capacity)], code: i64);
room!(HasIndex, [index(section)], code: i64);
room!(Inline, [], #[column(unique)] code: i64);
room!(Named, [unique(code)], code: i64);
room!(Checked, [check(remaining >= 0 && remaining <= capacity)], code: i64);
room!(LocalKeys, [index(section)], code: i64, note: Option<String>);
room!(IncomingKeys, [index(section), index(capacity, remaining)], #[column(unique)] code: i64);
room!(CombinedKeys, [index(section), index(capacity, remaining)], #[column(unique)] code: i64, note: Option<String>);

fn model<M: Model>(dir: &TempDir) -> Migrations {
    Migrations::new(dir.path()).model::<M>()
}

fn record<M: Model>(dir: &TempDir) -> Result<Migrations> {
    let state = model::<M>(dir);
    assert!(state.make()?.is_some());
    Ok(state)
}

fn branches<Base: Model>() -> Result<(TempDir, TempDir)> {
    let local = tempfile::tempdir()?;
    let source = tempfile::tempdir()?;
    record::<Base>(&local)?;
    fs::copy(
        local.path().join("000001.json"),
        source.path().join("000001.json"),
    )?;
    Ok((local, source))
}

fn merge(target: &Migrations, source: &TempDir, version: u32) -> Result<String> {
    let before = files(&target.path)?;
    let incoming = files(source.path())?;
    let tip = target.history()?.previous();
    let preview = target.preview_merge(source.path())?;
    assert_eq!(files(&target.path)?, before);
    let added = target.merge_from(source.path())?.unwrap();
    let history = target.ready()?;
    let (entry, _) = history.entries.last().unwrap();
    assert!(entry.reversible && entry.version == version && entry.parent == tip);
    assert!(target.merge_from(source.path())?.is_none());
    assert!(target.make()?.is_none());
    let mut preserved = files(&target.path)?;
    preserved.remove(added.file_name().unwrap());
    assert_eq!(preserved, before);
    assert_eq!(files(source.path())?, incoming);
    Ok(preview)
}

#[test]
fn disjoint_rule_removal_and_partial_duplicates_leave_only_missing_operations() -> Result<()> {
    room!(InlineChecked, [check(remaining >= 0 && remaining <= capacity)], #[column(unique)] code: i64);
    let (local, source) = branches::<Inline>()?;
    record::<InlineChecked>(&local)?;
    record::<Plain>(&source)?;
    let preview = merge(&model::<Checked>(&local), &source, 4)?;
    assert!(preview.contains("Remove column UNIQUE events.Room.code"));

    let (local, source) = branches::<Plain>()?;
    record::<Notes>(&local)?;
    record::<LocalKeys>(&local)?;
    record::<IncomingKeys>(&source)?;
    let preview = merge(&model::<CombinedKeys>(&local), &source, 4)?;
    assert!(
        preview.contains("UNIQUE events.Room.code")
            && preview.contains("INDEX(capacity, remaining)")
    );
    assert!(!preview.contains("INDEX(section)"));
    Ok(())
}

#[test]
fn related_columns_and_different_unique_declarations_are_conflicts() -> Result<()> {
    room!(Reversed, [unique(remaining, capacity)], code: i64);
    room!(ByPair, [index(capacity, remaining)], code: i64);
    room!(Below, [check(remaining < 10)], code: i64);
    let conflict = |local: &Migrations, source: &TempDir, field: &str| {
        reject(local, source.path(), &format!("events.Room.{field}"))
    };

    // Include the right-hand operand nested inside an AND.
    let (local, source) = branches::<Plain>()?;
    record::<Checked>(&source)?;
    conflict(&record::<ByCapacity>(&local)?, &source, "capacity")?;

    let (local, source) = branches::<Plain>()?;
    record::<Checked>(&source)?;
    conflict(&record::<Below>(&local)?, &source, "remaining")?;

    let (local, source) = branches::<Plain>()?;
    record::<Reversed>(&source)?;
    conflict(&record::<ByPair>(&local)?, &source, "capacity")?;

    let (local, source) = branches::<Plain>()?;
    record::<Inline>(&source)?;
    conflict(&record::<Named>(&local)?, &source, "code")
}

#[test]
fn never_flatten_intermediate_rules_or_synthesize_an_unregistered_combination() -> Result<()> {
    room!(IndexedChecked, [index(section), check(remaining >= 0 && remaining <= capacity)], code: i64);
    let (local, source) = branches::<Plain>()?;
    record::<HasIndex>(&local)?;
    record::<Plain>(&local)?;
    record::<Checked>(&source)?;
    reject(
        &model::<Checked>(&local),
        source.path(),
        "events.Room.section",
    )?;

    let (local, source) = branches::<Plain>()?;
    record::<Notes>(&local)?;
    record::<HasIndex>(&source)?;
    record::<Plain>(&source)?;
    reject(&model::<Notes>(&local), source.path(), "INDEX(section)")?;

    let (local, source) = branches::<Plain>()?;
    record::<Notes>(&local)?;
    record::<HasIndex>(&source)?;
    record::<IndexedChecked>(&source)?;
    reject(&model::<Notes>(&local), source.path(), "Incoming")?;

    let (local, source) = branches::<Plain>()?;
    record::<HasIndex>(&local)?;
    record::<Checked>(&source)?;
    reject(
        &model::<HasIndex>(&local),
        source.path(),
        "events.Room CHECK",
    )?;
    reject(
        &model::<Checked>(&local),
        source.path(),
        "events.Room INDEX(section)",
    )?;

    let (local, source) = branches::<Plain>()?;
    record::<ByCapacity>(&local)?;
    record::<Notes>(&source)?;
    record::<LocalKeys>(&source)?;
    reject(&model::<LocalKeys>(&local), source.path(), "Incoming")?;

    let (local, source) = branches::<Plain>()?;
    let index = "CREATE INDEX addon_code ON merge_room(code)";
    model::<Plain>(&local).module("addon", index).make()?;
    record::<Inline>(&source)?;
    reject(
        &model::<Inline>(&local).module("addon", index),
        source.path(),
        "module addon",
    )?;

    room!(Renamed, [], code: i64, description: Option<String>);
    let (local, source) = branches::<Notes>()?;
    let renamed = model::<Renamed>(&local);
    renamed.make_with(&[super::Upgrade::rename::<Renamed>("note", "description")])?;
    record::<LocalKeys>(&source)?;
    reject(&renamed, source.path(), "events.Room.description")
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn merged_keys_preserve_local_data_and_roll_back_only_the_new_constraints() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let (local, source) = branches::<Plain>()?;
    record::<Notes>(&local)?;
    let current = record::<LocalKeys>(&local)?;
    record::<IncomingKeys>(&source)?;
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    current.apply(&mut db).await?;
    sqlx::query(
        "INSERT INTO merge_room(id,section,capacity,remaining,code,note)
        VALUES (7,1,12,9,4,'기존'), (11,2,18,6,4,'다음'), (20,3,1,1,1,NULL)",
    )
    .execute(&mut db)
    .await?;
    sqlx::query("DELETE FROM merge_room WHERE id=20")
        .execute(&mut db)
        .await?;
    let merged = model::<CombinedKeys>(&local);
    merge(&merged, &source, 4)?;
    let committed_files = files(local.path())?;
    let status = merged.status(&mut db).await?;
    assert!(merged.apply(&mut db).await.is_err());
    assert_eq!(merged.status(&mut db).await?, status);
    let codes: Vec<i64> = sqlx::query_scalar("SELECT code FROM merge_room ORDER BY id")
        .fetch_all(&mut db)
        .await?;
    assert_eq!(codes, [4, 4]);
    sqlx::query("UPDATE merge_room SET code=5 WHERE id=11")
        .execute(&mut db)
        .await?;
    merged.apply(&mut db).await?;
    merged.check(&mut db).await?;
    let duplicate = "UPDATE merge_room SET code=4 WHERE id=11";
    assert!(sqlx::query(duplicate).execute(&mut db).await.is_err());
    merged.revert(&mut db).await?;
    assert_eq!(merged.status(&mut db).await?, status);
    sqlx::query(duplicate).execute(&mut db).await?;
    let note: String = sqlx::query_scalar("SELECT note FROM merge_room WHERE id=7")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(note, "기존");
    let next: i64 = sqlx::query_scalar(
        "INSERT INTO merge_room(section,capacity,remaining,code)
        VALUES (3,1,1,6) RETURNING id",
    )
    .fetch_one(&mut db)
    .await?;
    assert!(next > 20);
    sqlx::query("UPDATE merge_room SET code=5 WHERE id=11")
        .execute(&mut db)
        .await?;
    merged.apply(&mut db).await?;
    merged.check(&mut db).await?;

    let mut fresh = SqliteConnection::connect("sqlite::memory:").await?;
    merged.apply(&mut fresh).await?;
    merged.check(&mut fresh).await?;
    assert_eq!(files(local.path())?, committed_files);
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn check_replacement_preserves_local_rules_and_revalidates_the_inverse() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    room!(Original, [check(remaining < 10)], code: i64);
    room!(Local, [check(remaining < 10), check(code > 0)], code: i64);
    room!(Combined, [check(remaining >= 0 && remaining <= capacity), check(code > 0)], code: i64);
    let (local, source) = branches::<Original>()?;
    let current = record::<Local>(&local)?;
    record::<Checked>(&source)?;
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    current.apply(&mut db).await?;
    sqlx::query("INSERT INTO merge_room(section,capacity,remaining,code) VALUES (1,20,3,1)")
        .execute(&mut db)
        .await?;
    let merged = model::<Combined>(&local);
    let preview = merge(&merged, &source, 5)?;
    assert!(
        preview.contains("Remove events.Room CHECK") && preview.contains("Add events.Room CHECK")
    );
    assert!(!preview.contains("\"code\""));
    merged.apply(&mut db).await?;
    let bad_code = "UPDATE merge_room SET code=0";
    assert!(sqlx::query(bad_code).execute(&mut db).await.is_err());
    let increase = "UPDATE merge_room SET remaining=11";
    sqlx::query(increase).execute(&mut db).await?;
    assert!(merged.revert(&mut db).await.is_err());
    merged.check(&mut db).await?;
    sqlx::query("UPDATE merge_room SET remaining=3")
        .execute(&mut db)
        .await?;
    merged.revert(&mut db).await?;
    assert!(sqlx::query(increase).execute(&mut db).await.is_err());
    assert!(sqlx::query(bad_code).execute(&mut db).await.is_err());
    sqlx::query("UPDATE merge_room SET remaining=-1")
        .execute(&mut db)
        .await?;
    assert!(merged.apply(&mut db).await.is_err());

    let mut fresh = SqliteConnection::connect("sqlite::memory:").await?;
    merged.apply(&mut fresh).await?;
    merged.check(&mut fresh).await?;
    assert!(
        sqlx::query("INSERT INTO merge_room(section,capacity,remaining,code) VALUES (1,1,2,4)")
            .execute(&mut fresh)
            .await
            .is_err()
    );
    Ok(())
}
