use std::fs;
use tempfile::tempdir;

use super::{MigrationChange, Migrations};
use crate::{
    Result,
    data::{Key, Model},
};

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
pub(super) struct Tag {
    pub id: Key<Tag>,
    #[column(max_len = 60, unique)]
    pub name: String,
}

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
pub(super) struct Extended {
    pub id: Key<Extended>,
    #[column(max_len = 60, unique)]
    pub name: String,
    pub slug: Option<String>,
    pub note: Option<String>,
}

// A P0 snapshot independent of the current SQL generator.
pub(super) fn legacy(dir: &std::path::Path) -> Result<()> {
    let initial = serde_json::json!({
        "version":1, "id":1, "parent":null, "reversible":false,
        "before":{"models":{},"modules":{}},
        "after":{"models":{"catalog.Tag":{"name":"catalog_tag","columns":[
            {"name":"id","kind":"Key","nullable":false,"unique":false},
            {"name":"name","kind":"Text","nullable":false,"unique":true,"max_len":60}
        ]}},"modules":{}},
        "statements":[r#"CREATE TABLE "catalog_tag" ("id" INTEGER PRIMARY KEY AUTOINCREMENT CHECK ("id" > 0), "name" TEXT COLLATE BINARY CHECK (instr("name", char(0)) = 0 AND length("name") <= 60) NOT NULL UNIQUE) STRICT"#]
    });
    fs::write(dir.join("000001.json"), serde_json::to_vec(&initial)?)?;
    Ok(())
}

#[test]
fn p0_history_accepts_portable_followups_without_rewriting_the_predecessor() -> Result<()> {
    let dir = tempdir()?;
    legacy(dir.path())?;
    let first = Migrations::new(dir.path()).model::<Tag>();
    let original = fs::read(dir.path().join("000001.json"))?;
    assert!(first.make()?.is_none());
    let next = Migrations::new(dir.path()).model::<Extended>();
    assert!(next.make()?.is_some());
    assert!(next.make()?.is_none());
    assert_eq!(original, fs::read(dir.path().join("000001.json"))?);
    let history = next.ready()?;
    assert_eq!(history.entries.len(), 2);
    assert_eq!(history.entries[1].0.operations.len(), 2);
    Ok(())
}

#[test]
fn history_check_reports_unrecorded_storage_and_preserves_the_original_chain() -> Result<()> {
    let root = tempdir()?;
    let dir = root.path().join("migrations");
    Migrations::new(&dir).check_history()?;
    assert!(!dir.exists());

    fs::create_dir(&dir)?;
    legacy(&dir)?;
    let first = dir.join("000001.json");
    let bytes = fs::read(&first)?;
    Migrations::new(&dir).model::<Tag>().check_history()?;

    let next = Migrations::new(&dir)
        .model::<Extended>()
        .module("notices", "CREATE TABLE notices (id INTEGER PRIMARY KEY);");
    next.validate()?;
    let drift = next.check_history().unwrap_err().to_string();
    for name in ["catalog.Tag.slug", "catalog.Tag.note", "notices"] {
        assert!(drift.contains(name), "{drift}");
    }
    assert!(!drift.contains("CREATE TABLE"));
    let preview = next.preview()?.unwrap();
    assert_eq!(
        (preview.id, preview.version, preview.reversible),
        (2, 2, false)
    );
    assert_eq!(
        preview.changes,
        [
            MigrationChange::AddModule {
                name: "notices".into()
            },
            MigrationChange::AddColumn {
                model: "catalog.Tag".into(),
                column: "slug".into()
            },
            MigrationChange::AddColumn {
                model: "catalog.Tag".into(),
                column: "note".into()
            },
        ]
    );
    assert!(!serde_json::to_string(&preview)?.contains("CREATE TABLE"));
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    assert_eq!(fs::read(&first)?, bytes);

    let second = next.make()?.unwrap();
    let recorded = fs::read(&second)?;
    let file: serde_json::Value = serde_json::from_slice(&recorded)?;
    assert_eq!(file["operations"], serde_json::to_value(&preview.changes)?);
    assert!(next.preview()?.is_none());
    next.check_history()?;
    // A predecessor edited only in whitespace still invalidates the chain.
    let mut changed = bytes;
    changed.push(b'\n');
    fs::write(&first, &changed)?;
    assert!(next.check_history().is_err());
    assert!(next.preview().is_err());
    assert_eq!(fs::read(&first)?, changed);
    assert_eq!(fs::read(&second)?, recorded);
    Ok(())
}

#[test]
fn preview_reports_reversible_indexes_and_rejects_unpublishable_history() -> Result<()> {
    #[derive(Model)]
    #[model(name = "catalog.Tag", table = "catalog_tag", index(name))]
    struct Indexed {
        id: Key<Self>,
        #[column(max_len = 60, unique)]
        name: String,
    }

    #[derive(Model)]
    #[model(name = "catalog.Tag", table = "catalog_tag", unique(name))]
    struct Overlapping {
        id: Key<Self>,
        #[column(max_len = 60, unique)]
        name: String,
    }

    let root = tempdir()?;
    let dir = root.path().join("migrations");
    let invalid = Migrations::new(&dir).model::<Overlapping>();
    assert!(invalid.preview().is_err());
    assert!(invalid.make().is_err());
    assert!(!dir.exists());

    Migrations::new(&dir).model::<Tag>().make()?;
    // An additional module blocks the full diff before the writer can
    // validate the duplicate unique declaration. Review must reject it too.
    let mixed = invalid.module(
        "extras",
        "CREATE TABLE extra_storage (id INTEGER PRIMARY KEY)",
    );
    assert!(mixed.review_draft().is_err());
    let indexed = Migrations::new(&dir).model::<Indexed>();
    let preview = indexed.preview()?.unwrap();
    assert!(preview.reversible);
    assert_eq!(
        preview.changes,
        [MigrationChange::AlterKey {
            model: "catalog.Tag".into(),
            columns: vec!["name".into()],
            unique: false,
            add: true
        }]
    );
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    Ok(())
}
