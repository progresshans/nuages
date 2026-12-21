//! SQLite applies every pending change and completion record atomically.
use std::collections::{BTreeMap, BTreeSet};

use sqlx::{AssertSqlSafe, Connection, SqliteConnection};

use super::{
    Change, HISTORY, History, Migration, Migrations, Schema, Table, schema::ident, upgrade::Edit,
};
use crate::error::{Error, Result};

const CREATE_HISTORY: &str = "CREATE TABLE nuages_migrations (
    id INTEGER PRIMARY KEY,
    checksum TEXT NOT NULL,
    status TEXT NOT NULL,
    completed_steps INTEGER NOT NULL,
    applied_at INTEGER NOT NULL DEFAULT (unixepoch())
)";

pub(super) struct Statement {
    sql: String,
    values: Vec<String>,
    check: bool,
}

impl Statement {
    fn new(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            values: Vec::new(),
            check: false,
        }
    }
    fn bind(sql: impl Into<String>, values: Vec<String>) -> Self {
        Self {
            sql: sql.into(),
            values,
            check: false,
        }
    }
}

pub(super) fn compile(entry: &Migration) -> Result<Vec<Statement>> {
    let mut script = Vec::new();
    for op in &entry.operations {
        if let Change::Transform { model, edits } = op {
            rebuild(&mut script, &entry.after, &entry.after.models[model], edits)?;
        } else {
            script.extend(
                entry
                    .after
                    .sqlite_steps(std::slice::from_ref(op))?
                    .into_iter()
                    .map(Statement::new),
            );
        }
    }
    Ok(script)
}

// SQLite 3.38 cannot add NOT NULL without a lasting default. Follow the
// documented create-copy-drop-rename order in a single writer transaction.
fn rebuild(
    script: &mut Vec<Statement>,
    schema: &Schema,
    table: &Table,
    edits: &[Edit],
) -> Result<()> {
    let original = &table.name;
    let temp = format!("nuages_rebuild_{original}");
    let source = ident(original);
    let destination = ident(&temp);
    let mut values = Vec::new();
    let mut targets = Vec::new();
    let mut copies = Vec::new();
    for column in &table.columns {
        targets.push(ident(&column.name));
        match edits.iter().find(|edit| edit.destination() == column.name) {
            Some(Edit::Rename { from, .. }) => copies.push(ident(from)),
            Some(Edit::Fill { value, .. }) => {
                copies.push("?".into());
                values.push(value.clone());
            }
            Some(Edit::FillBool { value, .. }) => {
                // The bound values are strings. Compare as INTEGER in EXCEPT
                // as well as inserting into the new STRICT table.
                copies.push("CAST(? AS INTEGER)".into());
                values.push(i64::from(*value).to_string());
            }
            Some(Edit::Widen { .. }) | None => copies.push(ident(&column.name)),
        }
    }
    let targets = targets.join(", ");
    let select = format!("SELECT {} FROM main.{source}", copies.join(", "));
    script.push(Statement::new(table.sqlite_create_as(schema, &temp)?));
    script.push(Statement::bind(
        format!("INSERT INTO main.{destination} ({targets}) {select}"),
        values.clone(),
    ));
    // The projection includes the unique id, so equal counts and an empty
    // difference verify every preserved value before the old table is dropped.
    script.push(Statement {
        sql: format!(
            "SELECT 1 WHERE (SELECT COUNT(*) FROM main.{source}) <>
                 (SELECT COUNT(*) FROM main.{destination})
             OR EXISTS ({select} EXCEPT SELECT {targets} FROM main.{destination})"
        ),
        values,
        check: true,
    });
    // Preserve the issuance high-water mark even when the table is empty.
    script.push(Statement::bind(
        "INSERT INTO main.sqlite_sequence(name,seq)
         SELECT ?,seq FROM main.sqlite_sequence
         WHERE name=? AND NOT EXISTS (SELECT 1 FROM main.sqlite_sequence WHERE name=?)",
        vec![temp.clone(), original.clone(), temp.clone()],
    ));
    script.push(Statement::bind(
        "UPDATE main.sqlite_sequence
         SET seq=MAX(seq,COALESCE((SELECT seq FROM main.sqlite_sequence WHERE name=?),seq))
         WHERE name=?",
        vec![original.clone(), temp],
    ));
    script.push(Statement::new(format!("DROP TABLE main.{source}")));
    script.push(Statement::new(format!(
        "ALTER TABLE main.{destination} RENAME TO {source}"
    )));
    script.extend(table.index_sql().map(|(_, sql)| Statement::new(sql)));
    Ok(())
}

impl History {
    fn rebuilding(&self, from: usize) -> bool {
        self.entries[from..].iter().any(|(m, _)| m.version == 3)
    }

    async fn applied(&self, conn: &mut SqliteConnection, rebuilding: bool) -> Result<usize> {
        let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(&mut *conn)
            .await?;
        if fk != i64::from(!rebuilding) {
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
        if parts.as_slice() < &[3, 38] {
            return Err(Error::Schema(
                "SQLite 3.38 or later is required for STRICT tables and unixepoch()".into(),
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
                    || steps != entry.script.len() as i64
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

impl Migrations {
    async fn inspect(&self, conn: &mut SqliteConnection) -> Result<(History, usize)> {
        let history = self.ready()?;
        let mut tx = conn.begin().await?;
        let applied = history.applied(&mut tx, false).await;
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
            "SQLite BEGIN IMMEDIATE (one writer). Back up before applying. No automatic reversal after commit.\n",
        );
        if history.rebuilding(applied) {
            output.push_str(
                "-- Table rewrite on a dedicated connection, foreign_key_check before commit.\n",
            );
        }
        if applied == 0 {
            output.push_str(&format!("{CREATE_HISTORY};\n"));
        }
        for (entry, _) in &history.entries[applied..] {
            output.push_str(&format!("-- {:06}\n", entry.id));
            for step in &entry.script {
                if !step.values.is_empty() {
                    output.push_str(&format!(
                        "-- Bind {}\n",
                        serde_json::to_string(&step.values)?
                    ));
                }
                output.push_str(&step.sql);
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
        let rebuild = if history.rebuilding(0) {
            let mut read = conn.begin().await?;
            let count = history.applied(&mut read, false).await?;
            read.rollback().await?;
            history.rebuilding(count)
        } else {
            false
        };
        if rebuild {
            // DROP TABLE with foreign_keys enabled performs implicit child
            // actions. This dedicated connection is discarded on cancellation.
            sqlx::query("PRAGMA foreign_keys=OFF")
                .execute(&mut *conn)
                .await?;
        }
        let result = Self::transaction(&history, conn, rebuild).await;
        if rebuild {
            sqlx::query("PRAGMA foreign_keys=ON")
                .execute(&mut *conn)
                .await?;
        }
        result
    }

    async fn transaction(
        history: &History,
        conn: &mut SqliteConnection,
        rebuild: bool,
    ) -> Result<usize> {
        let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
        match Self::execute(history, &mut tx, rebuild).await {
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

    async fn execute(
        history: &History,
        conn: &mut SqliteConnection,
        rebuild: bool,
    ) -> Result<usize> {
        let applied = history.applied(conn, rebuild).await?;
        if applied == history.entries.len() {
            return Ok(0);
        }
        if applied == 0 {
            sqlx::query(CREATE_HISTORY).execute(&mut *conn).await?;
        }
        for (entry, checksum) in &history.entries[applied..] {
            for (index, step) in entry.script.iter().enumerate() {
                let mut statement = sqlx::query(AssertSqlSafe(step.sql.as_str()));
                for value in &step.values {
                    statement = statement.bind(value);
                }
                if step.check {
                    if statement.fetch_optional(&mut *conn).await?.is_some() {
                        return Err(Error::Schema(format!(
                            "migration {} failed row verification",
                            entry.id
                        )));
                    }
                } else {
                    statement.execute(&mut *conn).await.map_err(|err| {
                        Error::Schema(format!(
                            "migration {}, statement {} failed: {err}",
                            entry.id,
                            index + 1
                        ))
                    })?;
                }
            }
            sqlx::query(
                "INSERT INTO main.nuages_migrations(id,checksum,status,completed_steps)
                 VALUES (?,?,'applied',?)",
            )
            .bind(entry.id as i64)
            .bind(checksum)
            .bind(entry.script.len() as i64)
            .execute(&mut *conn)
            .await?;
        }
        if rebuild
            && sqlx::query("PRAGMA main.foreign_key_check")
                .fetch_optional(&mut *conn)
                .await?
                .is_some()
        {
            return Err(Error::Schema(
                "foreign key check failed after SQLite rewrite".into(),
            ));
        }
        if history.applied(conn, rebuild).await? != history.entries.len() {
            return Err(Error::Schema(
                "migration did not reach the expected schema".into(),
            ));
        }
        Ok(history.entries.len() - applied)
    }
}
