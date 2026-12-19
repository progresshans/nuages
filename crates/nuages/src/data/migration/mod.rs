//! One append-only logical history. Engines compile their own DDL from the
//! recorded storage states. Files cannot supply executable server SQL.
mod schema;
#[cfg(any(feature = "postgres", feature = "mysql"))]
mod server;
#[cfg(feature = "sqlite")]
mod sqlite;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::PathBuf};

use super::{Field, Model};
use crate::error::{Error, Result};
use schema::{Change, Schema, Table};

const HISTORY: &str = "nuages_migrations";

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
    // P0 stored SQLite SQL. Check these exact statements for v1, and
    // reconstruct the same representation for SQLite when reading v2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    statements: Vec<String>,
    reversible: bool,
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
    latest: Schema,
}

impl History {
    fn previous(&self) -> Option<Previous> {
        self.entries.last().map(|(entry, checksum)| Previous {
            id: entry.id,
            checksum: checksum.clone(),
        })
    }
}

pub struct Migrations {
    path: PathBuf,
    modules: Vec<(String, String)>,
    models: Vec<(&'static str, &'static str, &'static [Field])>,
}

impl Migrations {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            modules: Vec::new(),
            models: Vec::new(),
        }
    }

    /// Register trusted CREATE TABLE/INDEX statements from a framework module.
    /// A configurable module must validate its identifiers before generating
    /// SQL. Its definition is fixed once it enters migration history.
    pub fn module(mut self, name: &str, sql: impl Into<String>) -> Self {
        self.modules.push((name.to_owned(), sql.into()));
        self
    }

    pub fn model<M: Model>(mut self) -> Self {
        self.models.push((M::NAME, M::TABLE, M::FIELDS));
        self
    }

    fn schema(&self) -> Result<Schema> {
        let mut schema = Schema::default();
        for (name, source) in &self.modules {
            if schema
                .modules
                .insert(name.clone(), source.trim().into())
                .is_some()
            {
                return Err(Error::Schema(format!("duplicate module {name}")));
            }
        }
        for &(name, table, fields) in &self.models {
            if schema
                .models
                .insert(name.into(), Table::from_model(table, fields)?)
                .is_some()
            {
                return Err(Error::Schema(format!("duplicate model {name}")));
            }
        }
        schema.catalog()?;
        Ok(schema)
    }

    pub fn validate(&self) -> Result<()> {
        self.schema().map(drop)
    }

    fn history(&self) -> Result<History> {
        let mut history = History::default();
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
            let operations = entry.after.changes_from(&history.latest)?;
            let valid = match entry.version {
                1 => {
                    entry.operations.is_empty()
                        && entry.statements == entry.after.sqlite_steps(&operations)?
                }
                2 => entry.statements.is_empty() && entry.operations == operations,
                _ => false,
            };
            if !valid
                || entry.id != id
                || path != self.path.join(format!("{id:06}.json"))
                || entry.parent != history.previous()
                || entry.before != history.latest
                || entry.reversible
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
                entry.statements = entry.after.sqlite_steps(&entry.operations)?;
            }
            history.latest = entry.after.clone();
            history
                .entries
                .push((entry, hex::encode(Sha256::digest(bytes))));
        }
        Ok(history)
    }

    fn pending(&self) -> Result<(History, Schema, Vec<Change>)> {
        let mut current = self.schema()?;
        let history = self.history()?;
        current.align(&history.latest);
        let steps = current.changes_from(&history.latest)?;
        Ok((history, current, steps))
    }

    fn ready(&self) -> Result<History> {
        let (history, _, steps) = self.pending()?;
        if !steps.is_empty() {
            return Err(Error::Schema(
                "unrecorded model changes, run migrations make first".into(),
            ));
        }
        Ok(history)
    }

    pub fn make(&self) -> Result<Option<PathBuf>> {
        let (history, after, operations) = self.pending()?;
        if operations.is_empty() {
            return Ok(None);
        }
        let id = history.entries.len() + 1;
        let file = Migration {
            version: 2,
            id,
            parent: history.previous(),
            before: history.latest,
            after,
            operations,
            statements: Vec::new(),
            reversible: false,
        };
        fs::create_dir_all(&self.path)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.path)?;
        serde_json::to_writer_pretty(&mut temp, &file)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        let path = self.path.join(format!("{id:06}.json"));
        temp.persist_noclobber(&path).map_err(|err| err.error)?;
        Ok(Some(path))
    }
}
