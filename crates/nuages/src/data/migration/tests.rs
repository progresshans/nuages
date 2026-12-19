use std::fs;
use tempfile::tempdir;

use super::Migrations;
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
