//! Only a complete, verified initial model schema can become migration 1.
//! Never stamp an arbitrary snapshot or synthesize previous data migrations.
use super::{Change, Historical, Migrations, Schema};
use crate::{
    Database, Error, Result,
    data::{Kind, ObjectId},
    db::{Dialect, Open, Pool},
};
use std::{collections::BTreeMap, path::Path};

#[cfg(test)]
pub(super) mod tests;

const EXPECTED: &str = "baseline needs exactly one initial model-only migration (v1 or v2)";
const REFERENCE: &str = "server baseline needs a separate, verified installation of the same migration via NUAGES_BASELINE_REFERENCE_URL";
pub(super) const RECORDED: &str =
    "migration history already exists. Use migrations status and apply";

impl Migrations {
    pub(crate) async fn adopt(
        &self,
        root: &Path,
        target: &Database,
        reference: Option<&Database>,
        write: bool,
    ) -> Result<String> {
        let history = self.ready()?;
        let [(initial, _)] = history.entries.as_slice() else {
            return Err(Error::Schema(EXPECTED.into()));
        };
        if !matches!(initial.version, 1 | 2)
            || initial.operations.is_empty()
            || initial
                .operations
                .iter()
                .any(|op| !matches!(op, Change::CreateTable { .. }))
        {
            return Err(Error::Schema(EXPECTED.into()));
        }
        let source = match (target.dialect(), reference) {
            (Dialect::Sqlite, None) => None,
            (Dialect::Sqlite, Some(_)) => {
                return Err(Error::Schema(
                    "SQLite verifies the local file directly. Omit the baseline reference".into(),
                ));
            }
            (dialect, Some(db)) if db.dialect() == dialect => {
                Some(db.connect(root, 1, Open::Catalog).await?)
            }
            _ => return Err(Error::Schema(REFERENCE.into())),
        };
        let mode = if write { Open::Adopt } else { Open::Catalog };
        let destination = target.connect(root, 1, mode).await?;
        let result = async {
            match (&destination, &source) {
                #[cfg(feature = "sqlite")]
                (Pool::Sqlite(db, _), None) => {
                    let mut conn = db.acquire().await?;
                    conn.close_on_drop();
                    history.baseline_sqlite(&mut conn, write).await
                }
                #[cfg(feature = "postgres")]
                (Pool::Postgres(db, _), Some(Pool::Postgres(known, _))) => {
                    let mut reference = known.acquire().await?;
                    let mut conn = db.acquire().await?;
                    reference.close_on_drop();
                    conn.close_on_drop();
                    history.baseline_pg(&mut conn, &mut reference, write).await
                }
                #[cfg(feature = "mysql")]
                (Pool::MySql(db, _), Some(Pool::MySql(known, _))) => {
                    let mut reference = known.acquire().await?;
                    let mut conn = db.acquire().await?;
                    reference.close_on_drop();
                    conn.close_on_drop();
                    history
                        .baseline_mysql(&mut conn, &mut reference, write)
                        .await
                }
                _ => Err(Error::Internal),
            }
        }
        .await;
        destination.close().await;
        if let Some(source) = source {
            source.close().await;
        }
        let checked = result?;
        let action = if write { "Registered" } else { "Verified" };
        let note = if write {
            "Existing rows and keys preserved."
        } else {
            "No changes made. Stop writers and back up before using --write."
        };
        Ok(format!(
            "{action} initial migration 000001 ({} tables, {} rows). {note}",
            checked.keys.len(),
            checked.total
        ))
    }
}

pub(super) struct Checked {
    total: u64,
    keys: BTreeMap<String, Option<i64>>,
}

impl Checked {
    // A stale or exhausted generator is unsafe even if the current rows
    // have unique keys. Do not reseed from MAX(id) or allocate a probe key.
    pub(super) fn verify_next(&self, table: &str, next: Option<i64>) -> Result<()> {
        let maximum = self.keys.get(table).ok_or(Error::Internal)?.unwrap_or(0);
        if next.is_none_or(|value| value <= maximum) {
            return Err(Error::Schema(format!(
                "unsafe or exhausted key generator on {table}. Restore its issuance state before adopting"
            )));
        }
        Ok(())
    }
}

pub(super) fn models(schema: &Schema) -> Vec<String> {
    schema.models.keys().cloned().collect()
}

// Use the same typed decoder as historical data programs. This also checks
// application storage rules which are not expressible in every engine's DDL.
pub(super) async fn rows(mut db: Historical<'_>, schema: &Schema) -> Result<Checked> {
    let mut checked = Checked {
        total: 0,
        keys: BTreeMap::new(),
    };
    for (label, table) in &schema.models {
        let mut after = None;
        loop {
            let page = db.page(label,after,256).await.map_err(|_| Error::Schema(
                format!("cannot decode all existing rows of {label} using the initial storage definition")
            ))?;
            let Some(last) = page.last() else { break };
            checked.total += page.len() as u64;
            after = Some(last.id());
        }
        let max = match (table.column("id")?.kind, after) {
            (Kind::Key, Some(ObjectId::Integer(key))) => Some(key.get()),
            (Kind::Key, None) => None,
            (Kind::UuidKey, _) => None,
            _ => return Err(Error::Internal),
        };
        checked.keys.insert(table.name.clone(), max);
    }
    Ok(checked)
}
