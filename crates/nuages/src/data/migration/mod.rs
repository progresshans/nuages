//! Reviewable SQLite migrations. Making files never needs a live database.
//! Applying takes the writer lock before checking history and commits DDL and
//! completion records together. Unsupported changes stop before writes.
mod schema;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, Connection, SqliteConnection};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::PathBuf,
};

use super::{Field, Model};
use crate::error::{Error, Result};
use schema::{Schema, Table};

const HISTORY: &str = "nuages_migrations";
const CREATE_HISTORY: &str = "CREATE TABLE nuages_migrations (
    id INTEGER PRIMARY KEY,
    checksum TEXT NOT NULL,
    status TEXT NOT NULL,
    completed_steps INTEGER NOT NULL,
    applied_at INTEGER NOT NULL DEFAULT (unixepoch())
)";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Migration {
    version: u32,
    id: usize,
    parent: Option<Previous>,
    before: Schema,
    after: Schema,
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

    async fn applied(&self, conn: &mut SqliteConnection) -> Result<usize> {
        let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(&mut *conn)
            .await?;
        if fk != 1 {
            return Err(Error::Schema(
                "enable PRAGMA foreign_keys for every SQLite connection".into(),
            ));
        }
        let version: String = sqlx::query_scalar("SELECT sqlite_version()")
            .fetch_one(&mut *conn)
            .await?;
        let parts: Vec<_> = version
            .split('.')
            .take(2)
            .filter_map(|v| v.parse::<u32>().ok())
            .collect();
        if parts.as_slice() < &[3, 37] {
            return Err(Error::Schema(
                "SQLite 3.37 or later is required for STRICT tables".into(),
            ));
        }
        let latest = self.latest.catalog()?;
        let mut managed: BTreeSet<_> = latest.keys().map(|s| s.to_ascii_lowercase()).collect();
        managed.insert(HISTORY.into());
        // Include dependent objects and temporary shadows. A new unique index
        // or trigger changes writes even when CREATE TABLE itself is unchanged.
        // SQLite's implicit indexes have NULL SQL and follow the table DDL.
        let rows: Vec<(String, String, String, bool)> = sqlx::query_as(
            "SELECT name,tbl_name,sql,0 FROM main.sqlite_schema WHERE sql IS NOT NULL
             UNION ALL SELECT name,tbl_name,sql,1 FROM sqlite_temp_schema WHERE sql IS NOT NULL",
        )
        .fetch_all(&mut *conn)
        .await?;
        let mut actual = BTreeMap::new();
        for (name, owner, sql, temporary) in rows {
            if !managed.contains(&owner.to_ascii_lowercase())
                && !managed.contains(&name.to_ascii_lowercase())
            {
                continue;
            }
            if temporary
                || (name != HISTORY && !latest.contains_key(&name))
                || actual.insert(name.clone(), sql).is_some()
            {
                return Err(Error::Schema(format!(
                    "unexpected SQLite object {name} on {owner}, inspect its definition before retrying"
                )));
            }
        }
        let mut count = 0;
        if let Some(schema) = actual.get(HISTORY) {
            if schema != CREATE_HISTORY {
                return Err(Error::Schema("migration history table has drifted".into()));
            }
            let records: Vec<(i64, String, String, i64)> = sqlx::query_as(
                "SELECT id,checksum,status,completed_steps FROM main.nuages_migrations ORDER BY id",
            )
            .fetch_all(&mut *conn)
            .await?;
            if records.is_empty() {
                return Err(Error::Schema(
                    "empty migration history table, inspect the recorded schema before retrying"
                        .into(),
                ));
            }
            for (id, digest, status, steps) in records {
                let Some((entry, expected)) = self.entries.get(count) else {
                    return Err(Error::Schema(format!(
                        "missing migration {id} on disk, restore the applied history"
                    )));
                };
                if entry.id as i64 != id
                    || *expected != digest
                    || status != "applied"
                    || steps != entry.statements.len() as i64
                {
                    return Err(Error::Schema(format!(
                        "migration {id} has a checksum or completion mismatch, restore the applied file and verify the database"
                    )));
                }
                count += 1;
            }
        }

        let expected = if count == 0 {
            BTreeMap::new()
        } else {
            self.entries[count - 1].0.after.catalog()?
        };
        for name in latest.keys() {
            if actual.get(name) != expected.get(name) {
                return Err(Error::Schema(format!(
                    "SQLite schema drift at {name}, inspect the catalog and restore the expected definition before retrying"
                )));
            }
        }
        verify_references(conn, &expected).await?;
        Ok(count)
    }
}

async fn verify_references(
    conn: &mut SqliteConnection,
    schema: &BTreeMap<String, String>,
) -> Result<()> {
    // A new, empty SQLite child can reference a nonexistent table without
    // triggering foreign_key_check. Inspect declared targets as well as rows.
    let edges: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT DISTINCT child.name, fk."table"
           FROM main.sqlite_schema AS child, pragma_foreign_key_list(child.name, 'main') AS fk
           WHERE child.type = 'table'"#,
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut checked = BTreeSet::new();
    for (child, parent) in edges {
        if !schema.contains_key(&child) {
            continue;
        }
        if !schema
            .get(&parent)
            .is_some_and(|sql| sql.starts_with("CREATE TABLE "))
        {
            return Err(Error::Schema(format!(
                "unregistered foreign key target {child} -> {parent}"
            )));
        }
        if checked.insert(child.clone()) {
            let violation =
                sqlx::query("SELECT 1 FROM pragma_foreign_key_check(?, 'main') LIMIT 1")
                    .bind(&child)
                    .fetch_optional(&mut *conn)
                    .await
                    .map_err(|_| {
                        Error::Schema(format!("cannot verify foreign keys for {child}"))
                    })?;
            if violation.is_some() {
                return Err(Error::Schema(format!(
                    "foreign key violation in {child}, repair references before retrying"
                )));
            }
        }
    }
    Ok(())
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
            let entry: Migration = serde_json::from_slice(&bytes).map_err(|err| {
                Error::Schema(format!("invalid migration {}: {err}", path.display()))
            })?;
            let id = history.entries.len() + 1;
            if entry.version != 1
                || entry.id != id
                || path != self.path.join(format!("{id:06}.json"))
                || entry.parent != history.previous()
                || entry.before != history.latest
                || entry.reversible
                || entry.statements.is_empty()
                || entry.statements != entry.after.steps_from(&history.latest)?
            {
                return Err(Error::Schema(format!(
                    "invalid migration {id} or predecessor, restore the original history"
                )));
            }
            entry.after.catalog()?;
            history.latest = entry.after.clone();
            history
                .entries
                .push((entry, hex::encode(Sha256::digest(bytes))));
        }
        Ok(history)
    }

    fn pending(&self) -> Result<(History, Schema, Vec<String>)> {
        let mut current = self.schema()?;
        let history = self.history()?;
        current.align(&history.latest);
        let steps = current.steps_from(&history.latest)?;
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
        let (history, after, statements) = self.pending()?;
        if statements.is_empty() {
            return Ok(None);
        }
        let id = history.entries.len() + 1;
        let file = Migration {
            version: 1,
            id,
            parent: history.previous(),
            before: history.latest,
            after,
            statements,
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

    async fn inspect(&self, conn: &mut SqliteConnection) -> Result<(History, usize)> {
        let history = self.ready()?;
        let mut tx = conn.begin().await?;
        let applied = history.applied(&mut tx).await;
        tx.rollback().await?;
        Ok((history, applied?))
    }

    pub(crate) async fn status(&self, conn: &mut SqliteConnection) -> Result<String> {
        let (history, applied) = self.inspect(conn).await?;
        let mut output = String::new();
        for (entry, checksum) in history.entries {
            let state = if entry.id <= applied {
                "applied"
            } else {
                "pending"
            };
            output.push_str(&format!("{:06} {state} {checksum}\n", entry.id));
        }
        Ok(output)
    }

    pub(crate) async fn plan(&self, conn: &mut SqliteConnection) -> Result<String> {
        let (history, applied) = self.inspect(conn).await?;
        if applied == history.entries.len() {
            return Ok("No pending migrations.".into());
        }
        let mut output = String::from(
            "SQLite BEGIN IMMEDIATE (one writer), no table rewrite. Back up before applying. No automatic reversal after commit.\n",
        );
        if applied == 0 {
            output.push_str(&format!("{CREATE_HISTORY};\n"));
        }
        for (entry, _) in &history.entries[applied..] {
            output.push_str(&format!("-- {:06}\n", entry.id));
            for sql in &entry.statements {
                output.push_str(sql);
                output.push_str(";\n");
            }
        }
        Ok(output)
    }

    pub(crate) async fn check(&self, conn: &mut SqliteConnection) -> Result<()> {
        let (history, applied) = self.inspect(conn).await?;
        if applied < history.entries.len() {
            return Err(Error::Schema(
                "pending migrations, run migrations apply".into(),
            ));
        }
        Ok(())
    }

    pub(crate) async fn apply(&self, conn: &mut SqliteConnection) -> Result<usize> {
        let history = self.ready()?;
        let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
        let result = Self::execute(&history, &mut tx).await;
        match result {
            Ok(count) => {
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                Ok(count)
            }
            Err(err) => {
                tx.rollback().await?;
                Err(err)
            }
        }
    }

    async fn execute(history: &History, conn: &mut SqliteConnection) -> Result<usize> {
        let applied = history.applied(conn).await?;
        if applied == history.entries.len() {
            return Ok(0);
        }
        if applied == 0 {
            sqlx::query(CREATE_HISTORY).execute(&mut *conn).await?;
        }
        for (entry, checksum) in &history.entries[applied..] {
            for (index, sql) in entry.statements.iter().enumerate() {
                // The chain was reconstructed from additive diffs ending in
                // the application's own model definitions and static modules.
                sqlx::query(AssertSqlSafe(sql.as_str()))
                    .execute(&mut *conn)
                    .await
                    .map_err(|err| {
                        Error::Schema(format!(
                            "migration {}, statement {} failed: {err}",
                            entry.id,
                            index + 1
                        ))
                    })?;
            }
            sqlx::query(
                "INSERT INTO main.nuages_migrations(id,checksum,status,completed_steps)
                 VALUES (?,?,'applied',?)",
            )
            .bind(entry.id as i64)
            .bind(checksum)
            .bind(entry.statements.len() as i64)
            .execute(&mut *conn)
            .await?;
        }
        if history.applied(conn).await? != history.entries.len() {
            return Err(Error::Schema(
                "migration did not reach the expected schema".into(),
            ));
        }
        Ok(history.entries.len() - applied)
    }
}
