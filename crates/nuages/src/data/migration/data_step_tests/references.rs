//! One history with and without a later table rewrite. The same callback
//! catches immediate FK errors and can continue with the untouched rows.
use super::{
    DataMigration, Historical, Key, Migrations, ObjectId, Upgrade, UuidKey, UuidRef, Value,
};
use crate::{
    Error, Result,
    data::{Model, Ref},
};
use sqlx::{Connection, SqliteConnection};
use std::path::Path;

const TEAM: &str = "refs.Team";
const FOLDER: &str = "refs.Folder";
const CARD: &str = "refs.Card";

#[derive(Model)]
#[model(name = "refs.Team", table = "refs_team")]
struct Team {
    id: Key<Self>,
}

#[derive(Model)]
#[model(name="refs.Folder", table="refs_folder", scope=owner)]
struct Folder {
    id: UuidKey<Self>,
    #[column(on_delete=Restrict)]
    owner: Ref<Team>,
    #[column(on_delete=Restrict)]
    parent: Option<UuidRef<Self>>,
    label: String,
}

macro_rules! card {
    ($name:ident, $field:ident) => {
        #[derive(Model)]
        #[model(name="refs.Card", table="refs_card", scope=tenant, index(tenant,folder))]
        struct $name {
            id: Key<Self>,
            #[column(on_delete=Restrict)]
            tenant: Ref<Team>,
            #[column(on_delete=Restrict)]
            folder: Option<UuidRef<Folder>>,
            $field: String,
        }
    };
}
card!(Card, note);
card!(Latest, caption);

async fn populate(mut db: Historical<'_>) -> Result<()> {
    let a = db.insert(TEAM, &[]).await?;
    let b = db.insert(TEAM, &[]).await?;
    let folder = |owner, label: &str| {
        [
            ("owner_id", Value::Key(owner)),
            ("label", Value::Text(label.to_owned())),
        ]
    };
    let left = db.insert(FOLDER, &folder(a, "left")).await?;
    let right = db.insert(FOLDER, &folder(b, "right")).await?;
    db.update(FOLDER, right, &[("parent_id", Value::Key(right))])
        .await?;

    let card = |team, parent| {
        [
            ("tenant_id", Value::Key(team)),
            ("folder_id", parent),
            ("note", Value::Text("original".into())),
        ]
    };
    let missing = ObjectId::Integer(Key::new(99)?);
    for invalid in [card(missing, Value::Null), card(a, Value::Key(right))] {
        assert!(matches!(
            db.insert(CARD, &invalid).await,
            Err(Error::Constraint)
        ));
    }
    assert!(db.page(CARD, None, 1).await?.is_empty());
    let id = db.insert(CARD, &card(a, Value::Null)).await?;
    let changes = [
        ("folder_id", Value::Key(right)),
        ("note", Value::Text("invalid".into())),
    ];
    assert!(matches!(
        db.update(CARD, id, &changes).await,
        Err(Error::Constraint)
    ));
    let saved = db.get(CARD, id).await?;
    assert_eq!(saved.text("note")?, Some("original"));
    assert_eq!(saved.reference("folder_id")?, None);
    db.update(CARD, id, &[("folder_id", Value::Key(left))])
        .await?;
    assert!(matches!(
        db.update(CARD, id, &[("tenant_id", Value::Key(b))]).await,
        Err(Error::Constraint)
    ));
    assert_eq!(db.get(CARD, id).await?.reference("tenant_id")?, Some(a));
    Ok(())
}

// The callback only has access to Folder. An incoming link on Card must
// still prevent an organization change that would leave it orphaned.
async fn move_folder(mut db: Historical<'_>) -> Result<()> {
    let left = db
        .find(FOLDER, "label", Value::Text("left".into()))
        .await?
        .unwrap();
    let right = db
        .find(FOLDER, "label", Value::Text("right".into()))
        .await?
        .unwrap();
    let a = left.reference("owner_id")?.unwrap();
    let b = right.reference("owner_id")?.unwrap();
    assert!(matches!(
        db.update(FOLDER, left.id(), &[("owner_id", Value::Key(b))])
            .await,
        Err(Error::Constraint)
    ));
    assert_eq!(
        db.get(FOLDER, left.id()).await?.reference("owner_id")?,
        Some(a)
    );

    // A valid self-link follows its own row to the new organization.
    db.update(FOLDER, right.id(), &[("owner_id", Value::Key(a))])
        .await?;
    assert_eq!(
        db.get(FOLDER, right.id()).await?.reference("parent_id")?,
        Some(right.id())
    );
    Ok(())
}

fn models<C: Model>(path: &Path) -> Migrations {
    Migrations::new(path)
        .model::<Team>()
        .model::<Folder>()
        .model::<C>()
        .data_migration(DataMigration::new(
            "refs.seed",
            1,
            &[TEAM, FOLDER, CARD],
            |db| Box::pin(populate(db)),
        ))
        .data_migration(DataMigration::new("refs.move", 1, &[FOLDER], |db| {
            Box::pin(move_folder(db))
        }))
}

pub(super) async fn compare_replays() -> Result<()> {
    let root = tempfile::tempdir()?;
    let old = models::<Card>(root.path());
    old.make()?;
    old.make_data("refs.seed", 1)?;
    old.make_data("refs.move", 1)?;
    let mut live = SqliteConnection::connect(":memory:").await?;
    old.apply(&mut live).await?;

    let current = models::<Latest>(root.path());
    current.make_with(&[Upgrade::rename::<Latest>("note", "caption")])?;
    let mut fresh = SqliteConnection::connect(":memory:").await?;
    for conn in [&mut live, &mut fresh] {
        current.apply(conn).await?;
        current.check(conn).await?;
        let row: (i64, String) = sqlx::query_as(
            "SELECT COUNT(*), MIN(c.caption) FROM refs_card c JOIN refs_folder f
             ON c.tenant_id=f.owner_id AND c.folder_id=f.id AND f.label='left'",
        )
        .fetch_one(&mut *conn)
        .await?;
        assert_eq!(row, (1, "original".into()));
        let guards: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_temp_schema WHERE type='trigger'")
                .fetch_one(&mut *conn)
                .await?;
        assert_eq!(guards, 0);
    }
    Ok(())
}

async fn invalid_link(mut db: Historical<'_>) -> Result<()> {
    let team = db.insert(TEAM, &[]).await?;
    db.insert(
        CARD,
        &[
            ("tenant_id", Value::Key(team)),
            ("folder_id", Value::Key(ObjectId::Uuid(UuidKey::new_v4()?))),
            ("note", Value::Text("invalid".into())),
        ],
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn failed_replay_rolls_back_rows_and_drops_temporary_guards() -> Result<()> {
    let root = tempfile::tempdir()?;
    let add = |m: Migrations| {
        m.data_migration(DataMigration::new("refs.invalid", 1, &[TEAM, CARD], |db| {
            Box::pin(invalid_link(db))
        }))
    };
    let old = add(models::<Card>(root.path()));
    old.make()?;
    let mut conn = SqliteConnection::connect(":memory:").await?;
    old.apply(&mut conn).await?;
    old.make_data("refs.invalid", 1)?;
    let current = add(models::<Latest>(root.path()));
    current.make_with(&[Upgrade::rename::<Latest>("note", "caption")])?;
    assert!(matches!(
        current.apply(&mut conn).await,
        Err(Error::Constraint)
    ));
    let rows: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM refs_team), (SELECT COUNT(*) FROM refs_card),
         (SELECT COUNT(*) FROM nuages_migrations),
         (SELECT COUNT(*) FROM sqlite_temp_schema WHERE type='trigger')",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(rows, (0, 0, 1, 0));
    let enabled: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(&mut conn)
        .await?;
    assert_eq!(enabled, 1);
    Ok(())
}
