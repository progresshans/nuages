use super::super::{
    Migrations, Upgrade,
    tests::{Extended, legacy},
};
use crate::{
    Error, Result,
    data::{Key, Model},
};
use std::{collections::BTreeMap, ffi::OsString, fs, path::Path};
use tempfile::{TempDir, tempdir};

mod constraints;
pub(in crate::data::migration) mod ordered;

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
struct Notes {
    id: Key<Self>,
    #[column(max_len = 60, unique)]
    name: String,
    note: Option<String>,
}

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
struct Slugs {
    id: Key<Self>,
    #[column(max_len = 60, unique)]
    name: String,
    slug: Option<String>,
}

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
struct NumericNote {
    id: Key<Self>,
    #[column(max_len = 60, unique)]
    name: String,
    note: Option<i64>,
}

#[derive(Model)]
#[model(name = "catalog.Link", table = "catalog_link")]
struct Link {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    tag: crate::data::Ref<Extended>,
}

fn branch<M: Model>() -> Result<TempDir> {
    let dir = tempdir()?;
    legacy(dir.path())?;
    Migrations::new(dir.path()).model::<M>().make()?;
    Ok(dir)
}

fn files(path: &Path) -> Result<BTreeMap<OsString, Vec<u8>>> {
    let mut files = BTreeMap::new();
    for item in fs::read_dir(path)? {
        let item = item?;
        files.insert(item.file_name(), fs::read(item.path())?);
    }
    Ok(files)
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn append_to_an_applied_branch_preserving_data_and_all_input_files() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};

    let local = branch::<Notes>()?;
    let source = branch::<Slugs>()?;
    Migrations::new(source.path())
        .model::<Slugs>()
        .model::<Link>()
        .make()?;
    let original = files(local.path())?;
    let incoming = files(source.path())?;
    let mut conn = SqliteConnection::connect("sqlite::memory:").await?;
    Migrations::new(local.path())
        .model::<Notes>()
        .apply(&mut conn)
        .await?;
    sqlx::query("INSERT INTO catalog_tag (id,name,note) VALUES (7,'jazz','현장')")
        .execute(&mut conn)
        .await?;

    // The other deployed branch has a valid but different migration 2.
    // Refuse it, identify both versions, and leave the original ledger alone.
    let incoming_app = Migrations::new(source.path())
        .model::<Slugs>()
        .model::<Link>();
    let before: String = sqlx::query_scalar("SELECT checksum FROM nuages_migrations WHERE id=2")
        .fetch_one(&mut conn)
        .await?;
    let Err(Error::Schema(reason)) = incoming_app.apply(&mut conn).await else {
        panic!("divergent migration accepted")
    };
    assert!(
        reason.contains("migration 2: file checksum mismatch")
            && reason.contains(&before[..12])
            && reason.contains("applied branch"),
        "{reason}"
    );
    let after: String = sqlx::query_scalar("SELECT checksum FROM nuages_migrations WHERE id=2")
        .fetch_one(&mut conn)
        .await?;
    assert_eq!(before, after);

    // The combined Rust declaration puts slug first, but the local database
    // has already appended note. Its ordinal and checksum must stay intact.
    let app = Migrations::new(local.path())
        .model::<Extended>()
        .model::<Link>();
    let preview = app.preview_merge(source.path())?;
    assert!(preview.contains("catalog.Tag.slug") && preview.contains("catalog.Link"));
    assert_eq!(files(local.path())?, original);
    let added = app.merge_from(source.path())?.unwrap();
    assert_eq!(added, local.path().join("000003.json"));
    assert!(app.merge_from(source.path())?.is_none());
    assert!(app.make()?.is_none());
    assert_eq!(files(source.path())?, incoming);
    let mut merged = files(local.path())?;
    merged.remove(added.file_name().unwrap());
    assert_eq!(merged, original);

    assert_eq!(app.apply(&mut conn).await?, 1);
    assert_eq!(app.apply(&mut conn).await?, 0);
    let row: (String, String, Option<String>) =
        sqlx::query_as("SELECT name,note,slug FROM catalog_tag WHERE id=7")
            .fetch_one(&mut conn)
            .await?;
    assert_eq!(row, ("jazz".into(), "현장".into(), None));
    sqlx::query("INSERT INTO catalog_link(tag_id) VALUES (7)")
        .execute(&mut conn)
        .await?;
    assert!(
        sqlx::query("DELETE FROM catalog_tag WHERE id=7")
            .execute(&mut conn)
            .await
            .is_err()
    );
    let mut fresh = SqliteConnection::connect("sqlite::memory:").await?;
    app.apply(&mut fresh).await?;
    app.check(&mut fresh).await?;
    Ok(())
}

fn reject(app: &Migrations, source: &Path, diagnostic: &str) -> Result<()> {
    let before = files(&app.path)?;
    let incoming = files(source)?;
    let preview = app.preview_merge(source).unwrap_err();
    let merge = app.merge_from(source).unwrap_err();
    for error in [preview, merge] {
        assert!(
            matches!(error, Error::Schema(_)) && error.to_string().contains(diagnostic),
            "{error}"
        );
    }
    assert_eq!(files(&app.path)?, before);
    assert_eq!(files(source)?, incoming);
    Ok(())
}

#[test]
fn conflicting_types_and_unrecorded_app_changes_identify_the_field() -> Result<()> {
    let local = branch::<Notes>()?;
    let numeric = branch::<NumericNote>()?;
    let notes = Migrations::new(local.path()).model::<Notes>();
    reject(&notes, numeric.path(), "catalog.Tag.note")?;
    let source = branch::<Slugs>()?;
    reject(&notes, source.path(), "catalog.Tag.slug")?;
    let unrelated = Migrations::new(local.path())
        .model::<Extended>()
        .model::<Link>();
    reject(&unrelated, source.path(), "catalog.Link")
}

#[test]
fn two_independent_creations_are_not_edits_to_a_shared_model() -> Result<()> {
    let base = |path: &Path| {
        Migrations::new(path).module("base", "CREATE TABLE anchor (id INTEGER PRIMARY KEY);")
    };
    let local = tempdir()?;
    let source = tempdir()?;
    base(local.path()).make()?;
    base(source.path()).make()?;
    base(local.path()).model::<Notes>().make()?;
    base(source.path()).model::<Slugs>().make()?;
    reject(
        &base(local.path()).model::<Extended>(),
        source.path(),
        "catalog.Tag",
    )
}

#[test]
fn an_equivalent_schema_cannot_replace_a_common_checksum_or_hide_an_edit() -> Result<()> {
    let local = branch::<Notes>()?;
    let app = Migrations::new(local.path()).model::<Notes>();
    let source = branch::<Slugs>()?;
    Migrations::new(source.path())
        .model::<Notes>()
        .make_with(&[Upgrade::rename::<Notes>("slug", "note")])?;
    reject(&app, source.path(), "000003")?;

    // Same schema with different initial bytes, and an internally valid chain.
    let other = tempdir()?;
    legacy(other.path())?;
    let first = other.path().join("000001.json");
    let mut bytes = fs::read(&first)?;
    bytes.push(b'\n');
    fs::write(first, bytes)?;
    Migrations::new(other.path()).model::<Notes>().make()?;
    reject(&app, other.path(), "checksum")
}

#[test]
fn writing_rechecks_the_source_after_a_successful_preview() -> Result<()> {
    let local = branch::<Notes>()?;
    let source = branch::<Slugs>()?;
    let app = Migrations::new(local.path()).model::<Extended>();
    app.preview_merge(source.path())?;
    let path = source.path().join("000002.json");
    let mut file: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    file["parent"]["checksum"] = "unrelated".into();
    fs::write(path, serde_json::to_vec(&file)?)?;
    reject(&app, source.path(), "predecessor")
}

#[test]
fn duplicate_additions_in_one_branch_cannot_be_silently_coalesced() -> Result<()> {
    let local = branch::<Notes>()?;
    let source = branch::<Slugs>()?;
    let path = source.path().join("000002.json");
    let mut file: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let columns = file["after"]["models"]["catalog.Tag"]["columns"]
        .as_array_mut()
        .unwrap();
    columns.push(columns.last().unwrap().clone());
    let operations = file["operations"].as_array_mut().unwrap();
    operations.push(operations.last().unwrap().clone());
    fs::write(path, serde_json::to_vec(&file)?)?;
    let app = Migrations::new(local.path()).model::<Extended>();
    reject(&app, source.path(), "catalog.Tag.slug")
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn a_module_index_must_not_overtake_its_table() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let local = branch::<Notes>()?;
    let incoming = tempdir()?;
    legacy(incoming.path())?;
    let z = "CREATE TABLE z_parent (id INTEGER PRIMARY KEY)";
    let a = "CREATE INDEX ix_parent ON z_parent(id)";
    let source = Migrations::new(incoming.path())
        .model::<super::super::tests::Tag>()
        .module("z_table", z);
    source.make()?;
    let source = source.module("a_index", a);
    source.make()?;
    let mut db = SqliteConnection::connect("sqlite::memory:").await?;
    source.apply(&mut db).await?;
    let app = Migrations::new(local.path())
        .model::<Notes>()
        .module("z_table", z)
        .module("a_index", a);
    reject(&app, incoming.path(), "a_index")
}
