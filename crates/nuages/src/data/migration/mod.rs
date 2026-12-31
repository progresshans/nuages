//! A numbered prefix and optional app graph. Engines compile DDL from the
//! recorded storage states. Files cannot supply executable server SQL.
mod account;
mod backfill;
mod baseline;
pub(crate) mod catalog;
mod checks;
mod constraints;
pub use constraints::{ConditionalUnique, ConstraintPlan, ForeignConstraint, ModelConstraints};
mod data_step;
mod defaults;
mod deletion;
mod draft;
pub use draft::{FillKind, MigrationDecision, MigrationDraft};
mod historical;
pub use data_step::{DataMigration, DataStep};
pub use historical::{Historical, HistoricalField, HistoricalRow, HistoricalValue};
mod foreign;
mod generated;
mod graph;
pub use graph::{
    AppMergeReview, AppMigration, MigrationGraph, MigrationId, MigrationNode, MigrationPoint,
};
mod identity;
mod keys;
mod merge;
mod metadata;
pub use merge::{BranchPoint, BranchStep, MergeReview};
mod modules;
mod preflight;
mod removal;
mod rollout;
mod schema;
mod squash;
mod status;
pub use status::{MigrationRecord, MigrationRecovery, MigrationState, MigrationStatus};
mod target;
mod units;
mod upgrade;
pub use backfill::{
    Backfill, BackfillPlan, BackfillProgress, BackfillResume, BackfillStatus, BackfillStep,
};
pub use checks::{CheckExpr, CheckOp, CheckValue};
pub use preflight::{ColumnChange, MigrationChange, MigrationPreview};
pub use rollout::{MigrationImpact, MigrationRisk, Rollout, RolloutStage, RolloutStep};
pub use upgrade::Upgrade;
#[cfg(any(feature = "postgres", feature = "mysql"))]
mod server;
#[cfg(feature = "sqlite")]
mod sqlite;

#[cfg(test)]
mod check_tests;
#[cfg(test)]
mod composite;
#[cfg(test)]
mod data_step_tests;
#[cfg(test)]
mod default_tests;
#[cfg(test)]
mod foreign_tests;
#[cfg(test)]
mod identity_tests;
#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod module_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod upgrade_tests;
#[cfg(test)]
mod uuid_tests;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::PathBuf};

use super::Model;
use crate::error::{Error, Result};
use modules::Module;
use schema::{Change, Schema, Table};

const HISTORY: &str = "nuages_migrations";

/// Read a row named by a preflight or verification query. Use the stored
/// primary-key kind, never a cast that could truncate or coerce a UUID.
fn diagnostic_id(row: &crate::db::Row, index: usize, kind: super::Kind) -> Result<super::ObjectId> {
    use super::{Key, Kind, ObjectId};
    match kind {
        Kind::Key => Key::new(row.try_get(index)?).map(ObjectId::Integer),
        Kind::UuidKey => row.uuid_text(index)?.parse().map(ObjectId::Uuid),
        _ => return Err(Error::Internal),
    }
    .map_err(|_| Error::Storage)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Migration {
    version: u32,
    id: usize,
    parent: Option<Previous>,
    before: Schema,
    after: Schema,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    operations: Vec<Change>,
    // Only P0 stored SQLite SQL. Verify its exact spelling before replay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    statements: Vec<String>,
    #[cfg(feature = "sqlite")]
    #[serde(skip)]
    script: Vec<sqlite::Statement>,
    reversible: bool,
    // Bound during replay, never deserialized from disk.
    #[serde(skip)]
    program: Option<DataMigration>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Previous {
    id: usize,
    checksum: String,
}

#[derive(Default)]
struct History {
    entries: Vec<(Migration, String)>,
    replacements: squash::Replacements,
    graph: Option<Box<graph::Source>>,
    latest: Schema,
    target: Option<usize>,
}

impl History {
    fn previous(&self) -> Option<Previous> {
        self.entries.last().map(|(entry, checksum)| Previous {
            id: entry.id,
            checksum: checksum.clone(),
        })
    }
}

// A different file in the same slot is a common outcome when two
// branches were already deployed. Never echo arbitrary journal text.
fn checksum_conflict(id: i64, source: &str, stored: &str, local: &str) -> Error {
    fn short(value: &str) -> &str {
        if value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit()) {
            &value[..12]
        } else {
            "invalid"
        }
    }
    Error::Schema(format!(
        "migration {id}: {source} checksum mismatch (database {}, local {}). Restore the exact deployed history and generator. If branches diverged, base the merge on the applied branch. Do not edit the migration ledger",
        short(stored),
        short(local)
    ))
}

type TableFactory = fn() -> Result<Table>;

#[derive(Clone)]
pub struct Migrations {
    path: PathBuf,
    modules: Vec<(String, Module)>,
    models: Vec<(&'static str, TableFactory)>,
    programs: Vec<DataMigration>,
    target: Option<usize>,
    app_target: Option<graph::NamedTarget>,
    prefer_squash: bool,
    expansion: Option<(MigrationPoint, String)>,
}

impl Migrations {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            modules: Vec::new(),
            models: Vec::new(),
            programs: Vec::new(),
            target: None,
            app_target: None,
            prefer_squash: false,
            expansion: None,
        }
    }

    /// Register trusted CREATE TABLE/INDEX statements from a framework module.
    /// A configurable module must validate its identifiers before generating
    /// SQL. Its definition is fixed once it enters migration history.
    pub fn module(mut self, name: &str, sql: impl Into<String>) -> Self {
        self.modules
            .push((name.to_owned(), Module::Sql(sql.into().trim().to_owned())));
        self
    }

    pub fn model<M: Model>(self) -> Self {
        let mut migrations = self.model_only::<M>();
        for link in M::LINKS {
            migrations = (link.migrate)(migrations);
        }
        migrations
    }

    pub fn composite<M: super::CompositeModel>(mut self) -> Self {
        self.models.push((M::NAME, Table::from_composite::<M>));
        self
    }

    // The application registry has already expanded all implicit links.
    pub(crate) fn model_only<M: Model>(mut self) -> Self {
        self.models.push((M::NAME, Table::from_model::<M>));
        self
    }

    fn schema(&self) -> Result<Schema> {
        let mut schema = Schema::default();
        for (name, source) in &self.modules {
            if schema
                .modules
                .insert(name.clone(), source.clone())
                .is_some()
            {
                return Err(Error::Schema(format!("duplicate module {name}")));
            }
        }
        for &(name, table) in &self.models {
            if schema.models.insert(name.into(), table()?).is_some() {
                return Err(Error::Schema(format!("duplicate model {name}")));
            }
        }
        schema.catalog()?;
        Ok(schema)
    }

    pub(crate) fn validate_for(&self, dialect: crate::db::Dialect) -> Result<()> {
        self.validate_programs()?;
        self.schema()?.require_engine(dialect)
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_programs()?;
        self.schema().map(drop)
    }

    fn numbered(&self) -> Result<History> {
        self.validate_programs()?;
        let mut history = History {
            target: self.target,
            ..History::default()
        };
        if !self.path.try_exists()? {
            return Ok(history);
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.path)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                files.push(path);
            }
        }
        files.sort();
        for path in files {
            let bytes = fs::read(&path)?;
            let mut entry: Migration = serde_json::from_slice(&bytes).map_err(|err| {
                Error::Schema(format!("invalid migration {}: {err}", path.display()))
            })?;
            let id = history.entries.len() + 1;
            let operations = if matches!(entry.version, 3 | 6 | 7 | 8) {
                std::mem::take(&mut entry.operations)
            } else {
                entry.after.changes_from(&history.latest)?
            };
            let valid = match entry.version {
                1 => {
                    entry.operations.is_empty()
                        && entry.after.modules.values().all(|m| m.legacy().is_some())
                        && entry
                            .after
                            .models
                            .values()
                            .all(|t| t.checks.is_empty() && t.conditional_unique.is_empty())
                        && entry.statements == entry.after.sqlite_steps(&operations)?
                }
                2 | 4 | 5 => entry.statements.is_empty() && entry.operations == operations,
                8 => {
                    entry.statements.is_empty()
                        && removal::replay(&history.latest, &entry.after, &operations)?
                }
                7 => {
                    entry.program = Some(self.resolve_program(&history, &operations)?);
                    entry.statements.is_empty() && entry.after == history.latest
                }
                6 => {
                    entry.statements.is_empty()
                        && identity::replay(&history.latest, &entry.after, &operations)?
                }
                3 => {
                    entry.statements.is_empty()
                        && upgrade::replay(&history.latest, &entry.after, &operations)?
                }
                _ => false,
            };
            if !valid
                || entry.id != id
                || path != self.path.join(format!("{id:06}.json"))
                || entry.parent != history.previous()
                || entry.before != history.latest
                || entry.reversible
                    != (matches!(entry.version, 4 | 5)
                        || entry
                            .program
                            .as_ref()
                            .is_some_and(DataMigration::reversible))
                || operations
                    .iter()
                    .any(|op| op.reversible_version() != entry.reversible.then_some(entry.version))
                || operations.is_empty()
            {
                return Err(Error::Schema(format!(
                    "invalid migration {id} or predecessor, restore the original history"
                )));
            }
            entry.after.catalog()?;
            entry.operations = operations;
            // Never execute text from a file without regenerating it.
            #[cfg(feature = "sqlite")]
            {
                entry.script = sqlite::compile(&entry)?;
            }
            history.latest = entry.after.clone();
            history
                .entries
                .push((entry, hex::encode(Sha256::digest(bytes))));
        }
        Ok(history)
    }

    fn pending(&self, history: &History) -> Result<(Schema, Vec<Change>)> {
        let mut current = self.schema()?;
        current.align(&history.latest);
        let steps = current.changes_from(&history.latest)?;
        Ok((current, steps))
    }

    fn ready(&self) -> Result<History> {
        if let Some((from, checksum)) = &self.expansion {
            return self.expanded_history(from, checksum);
        }
        self.ready_at(&MigrationPoint::Number(0))
            .map(|(history, _)| history)
    }

    fn ready_at(&self, point: &MigrationPoint) -> Result<(History, usize)> {
        let (history, through) = self.history_at(point, true)?;
        let (_, steps) = self.pending(&history)?;
        if !steps.is_empty() {
            return Err(preflight::unrecorded(&history, &steps));
        }
        Ok((history, through))
    }

    pub fn make(&self) -> Result<Option<PathBuf>> {
        self.make_with(&[])
    }

    /// Author explicit data changes once. Applying or replaying the resulting
    /// history needs no Rust callback and never infers renames or data values.
    pub fn make_with(&self, upgrades: &[Upgrade]) -> Result<Option<PathBuf>> {
        self.draft(upgrades)?
            .map(|file| self.append(&file))
            .transpose()
    }

    fn draft(&self, upgrades: &[Upgrade]) -> Result<Option<Migration>> {
        let history = self.history()?;
        let (after, operations) = if upgrades.is_empty() {
            self.pending(&history)?
        } else {
            let mut after = self.schema()?;
            let changes = upgrade::requested(&history.latest, &mut after, upgrades)?;
            (after, changes)
        };
        Self::numbered_draft(history, after, operations, !upgrades.is_empty())
    }

    fn numbered_draft(
        history: History,
        after: Schema,
        operations: Vec<Change>,
        explicit: bool,
    ) -> Result<Option<Migration>> {
        if operations.is_empty() {
            return Ok(None);
        }
        history.numbered_only()?;
        let id = history.entries.len() + 1;
        let reversible = operations[0].reversible_version();
        Ok(Some(Migration {
            version: match &operations[0] {
                Change::RenameModel { .. } => 6,
                Change::DropColumn { .. } | Change::DropTable { .. } => 8,
                _ => reversible.unwrap_or(if explicit { 3 } else { 2 }),
            },
            id,
            parent: history.previous(),
            before: history.latest,
            after,
            operations,
            statements: Vec::new(),
            #[cfg(feature = "sqlite")]
            script: Vec::new(),
            reversible: reversible.is_some(),
            program: None,
        }))
    }

    fn append(&self, file: &Migration) -> Result<PathBuf> {
        file.check_for_write()?;
        fs::create_dir_all(&self.path)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.path)?;
        temp.write_all(&file.encoded()?)?;
        temp.as_file().sync_all()?;
        let path = self.path.join(format!("{:06}.json", file.id));
        temp.persist_noclobber(&path).map_err(|err| err.error)?;
        Ok(path)
    }
}

impl Migration {
    fn encoded(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    fn check_for_write(&self) -> Result<()> {
        self.check_key_declarations()?;
        // A deeply nested expression can exceed the JSON reader's recursion
        // limit. Never publish a history file that cannot be replayed.
        if self.version == 5 || self.after.models.values().any(|t| !t.checks.is_empty()) {
            let bytes = serde_json::to_vec(self)?;
            let _: Migration = serde_json::from_slice(&bytes).map_err(|err| {
                Error::Schema(format!("cannot read generated CHECK history: {err}"))
            })?;
        }
        Ok(())
    }
}
