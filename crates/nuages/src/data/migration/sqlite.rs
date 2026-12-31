//! SQLite applies every pending change and completion record atomically.
mod baseline;
mod references;
#[cfg(test)]
mod serialization;
use std::collections::{BTreeMap, BTreeSet};

use sqlx::{AssertSqlSafe, Connection, SqliteConnection};

use super::{
    Change, HISTORY, History, Migration, Migrations, Schema, Table, schema::ident, upgrade::Edit,
};
use crate::{
    db::Dialect,
    error::{Error, Result},
};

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
    violation: Option<String>,
}

impl Statement {
    fn new(sql: impl Into<String>) -> Self {
        Self {
            sql: sql.into(),
            values: Vec::new(),
            violation: None,
        }
    }
    fn bind(sql: impl Into<String>, values: Vec<String>) -> Self {
        Self {
            sql: sql.into(),
            values,
            violation: None,
        }
    }
}

pub(super) fn compile(entry: &Migration) -> Result<Vec<Statement>> {
    // Compiled eagerly by the shared history reader when the sqlite
    // feature is present, even for PostgreSQL projects. Only the backend
    // may consume this script after checking the complete history.
    if entry.before.postgres_only() || entry.after.postgres_only() {
        return Ok(Vec::new());
    }
    let mut script: Vec<_> = super::upgrade::minimum_checks(entry)?
        .into_iter()
        .map(|check| Statement {
            sql: check.sql,
            values: Vec::new(),
            violation: Some(check.violation),
        })
        .collect();
    let owners = entry.owner_moves(Dialect::Sqlite);
    for owner in &owners {
        script.push(Statement {
            sql: owner.probe.clone(),
            values: vec![owner.to.clone()],
            violation: Some(format!("file owners already exist at {}", owner.to)),
        });
    }
    let mut expanded = BTreeSet::new();
    for op in &entry.operations {
        if matches!(op, Change::Data { .. } | Change::ColumnMetadata { .. }) {
            continue;
        }
        if let Change::AddColumn { model, .. } = op
            && let Some(table) = entry.sqlite_copy_target(op)
        {
            // SQLite cannot ALTER ADD a STORED column. Install the entire
            // final shape in one copy even if this step also adds ordinary
            // nullable columns. No as-yet-absent source appears in SELECT.
            if expanded.insert(model) {
                rebuild(
                    &mut script,
                    &entry.after,
                    table,
                    &[],
                    Some(&entry.before.models[model]),
                )?;
            }
        } else if let Change::DropTable { model } = op {
            let name = &entry.before.models[model].name;
            // An unmanaged child with ON DELETE CASCADE must not lose rows
            // when its parent is dropped. Check even empty and external tables.
            script.push(Statement {
                sql: r#"SELECT 1 FROM main.sqlite_schema AS child,
                       pragma_foreign_key_list(child.name,'main') AS fk
                       WHERE child.type='table' AND child.name<>? COLLATE NOCASE
                       AND fk."table"=? COLLATE NOCASE LIMIT 1"#
                    .into(),
                values: vec![name.clone(), name.clone()],
                violation: Some(format!("remove inbound references before dropping {name}")),
            });
            script.push(Statement::new(format!("DROP TABLE main.{}", ident(name))));
        } else if let Change::RenameModel { from, to } = op {
            let previous = &entry.before.models[from];
            let table = &entry.after.models[to];
            if previous.name != table.name {
                // Native RENAME rewrites inbound FKs. Rebuild only if the
                // CREATE statement embeds table-derived constraint names.
                script.push(Statement::new(format!(
                    "ALTER TABLE main.{} RENAME TO {}",
                    ident(&previous.name),
                    ident(&table.name)
                )));
                if entry.sqlite_copy_target(op).is_some() {
                    rebuild(&mut script, &entry.after, table, &[], None)?;
                } else {
                    for (name, _) in previous.index_sql() {
                        script.push(Statement::new(format!("DROP INDEX main.{}", ident(&name))));
                    }
                    script.extend(table.index_sql().map(|(_, sql)| Statement::new(sql)));
                }
            }
        } else if let Change::Transform { model, edits } = op {
            rebuild(
                &mut script,
                &entry.after,
                &entry.after.models[model],
                edits,
                None,
            )?;
        } else if let Change::AlterChecks { model, .. } | Change::DropColumn { model, .. } = op {
            rebuild(
                &mut script,
                &entry.after,
                &entry.after.models[model],
                &[],
                None,
            )?;
        } else if let Change::AlterKeys { model, add, remove } = op {
            let table = &entry.after.models[model];
            if entry.sqlite_copy_target(op).is_some() {
                // Named UNIQUE constraints are part of CREATE TABLE. Rebuild
                // once per table and re-create its complete final index set.
                rebuild(&mut script, &entry.after, table, &[], None)?;
            } else {
                for key in remove {
                    let name = key.name(table);
                    script.push(Statement::new(format!("DROP INDEX main.{}", ident(&name))));
                }
                for key in add {
                    let name = key.name(table);
                    let (_, sql) = table
                        .index_sql()
                        .find(|(n, _)| *n == name)
                        .ok_or(Error::Internal)?;
                    script.push(Statement::new(sql));
                }
            }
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
    for owner in owners {
        if let Some(update) = owner.update {
            script.push(Statement::bind(update, vec![owner.to, owner.from]));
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
    adding_to: Option<&Table>,
) -> Result<()> {
    let original = &table.name;
    let temp = format!("nuages_rebuild_{original}");
    let source = ident(original);
    let destination = ident(&temp);
    let mut values = Vec::new();
    let mut targets = Vec::new();
    let mut copies = Vec::new();
    for column in &table.columns {
        // Generated values are always recomputed, including when an
        // unrelated key, CHECK or ordinary column causes the rebuild.
        if column.generated.is_some()
            || adding_to.is_some_and(|old| !old.columns.iter().any(|c| c.name == column.name))
        {
            continue;
        }
        targets.push(ident(&column.name));
        match edits.iter().find(|edit| edit.destination() == column.name) {
            Some(Edit::AccountUuid { column }) => {
                let public = schema.uuid_identity()?.ok_or(Error::Internal)?;
                script.push(Statement {
                    sql: super::account::probe(original, column, public),
                    values: Vec::new(),
                    violation: Some(format!("missing prepared UUID for {original}.{column}")),
                });
                copies.push(format!(
                    "(SELECT mapped.id FROM main.{} AS mapped WHERE mapped.principal_id=src.{})",
                    ident(public),
                    ident(column)
                ));
            }
            Some(Edit::Rename { from, .. }) => copies.push(ident(from)),
            Some(Edit::Copy { from, .. }) => {
                copies.push(super::upgrade::copy_expression(
                    Dialect::Sqlite,
                    from,
                    column.kind,
                ));
            }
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
            Some(Edit::FillInteger { value, .. }) => {
                copies.push("CAST(? AS INTEGER)".into());
                values.push(value.to_string());
            }
            Some(
                Edit::ForeignKey { .. }
                | Edit::FromUnits { .. }
                | Edit::ToUnits { .. }
                | Edit::Widen { .. }
                | Edit::Narrow { .. }
                | Edit::Precision { .. }
                | Edit::Minimum { .. }
                | Edit::Nullability { .. }
                | Edit::BoolDefault { .. }
                | Edit::LiteralDefault { .. },
            )
            | None => copies.push(ident(&column.name)),
        }
    }
    let targets = targets.join(", ");
    let alias = if edits.iter().any(|e| matches!(e, Edit::AccountUuid { .. })) {
        " AS src"
    } else {
        ""
    };
    let select = format!("SELECT {} FROM main.{source}{alias}", copies.join(", "));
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
        violation: Some(format!("failed row verification on {original}")),
    });
    // A database with only UUID keys has no sqlite_sequence at all.
    if table.generated_integer_id() {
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
    }
    script.push(Statement::new(format!("DROP TABLE main.{source}")));
    script.push(Statement::new(format!(
        "ALTER TABLE main.{destination} RENAME TO {source}"
    )));
    script.extend(table.index_sql().map(|(_, sql)| Statement::new(sql)));
    Ok(())
}

impl Migration {
    // A DROP TABLE needs the same dedicated connection but does not copy rows.
    pub(super) fn sqlite_copy_target(&self, op: &Change) -> Option<&Table> {
        let model = match op {
            Change::AddColumn { model, .. } => {
                let old = &self.before.models[model];
                let table = &self.after.models[model];
                return table
                    .columns
                    .iter()
                    .skip(old.columns.len())
                    .any(|column| column.generated.is_some())
                    .then_some(table);
            }
            Change::RenameModel { from, to } => {
                let table = &self.after.models[to];
                return (self.before.models[from].name != table.name
                    && (!table.unique.is_empty() || !table.checks.is_empty()))
                .then_some(table);
            }
            Change::Transform { model, .. }
            | Change::AlterChecks { model, .. }
            | Change::DropColumn { model, .. } => model,
            Change::AlterKeys { model, add, remove }
                if add.iter().chain(remove).any(|key| key.table_unique()) =>
            {
                model
            }
            _ => return None,
        };
        Some(&self.after.models[model])
    }

    fn rebuilds(&self) -> bool {
        self.operations.iter().any(|op| {
            matches!(op, Change::DropTable { .. }) || self.sqlite_copy_target(op).is_some()
        })
    }

    async fn preflight(&self, conn: &mut SqliteConnection) -> Result<()> {
        if let Some(link) = self.foreign_key()?.filter(|link| link.adding) {
            let orphan = sqlx::query(AssertSqlSafe(link.probe()))
                .fetch_optional(&mut *conn)
                .await?;
            link.verify(orphan.map(crate::db::Row::Sqlite))?;
        }
        for check in self.checks(Dialect::Sqlite, false)? {
            let conflict = sqlx::query(AssertSqlSafe(check.sql.as_str()))
                .fetch_optional(&mut *conn)
                .await?;
            check.verify(conflict.map(crate::db::Row::Sqlite))?;
        }
        Ok(())
    }

    async fn record(&self, conn: &mut SqliteConnection, checksum: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO main.nuages_migrations(id,checksum,status,completed_steps)
             VALUES (?,?,'applied',?)",
        )
        .bind(self.id as i64)
        .bind(checksum)
        .bind(self.step_count())
        .execute(conn)
        .await?;
        Ok(())
    }

    pub(super) fn step_count(&self) -> i64 {
        self.script.len() as i64 + i64::from(self.program.is_some())
    }

    fn preview(&self, output: &mut String, reverse: bool) -> Result<()> {
        let direction = if self.reversible {
            "reversible"
        } else {
            "irreversible"
        };
        output.push_str(&format!("-- {:06} {direction}\n", self.id));
        if let Some(program) = &self.program {
            output.push_str(&program.preview(reverse));
        } else if self.operations.is_empty() {
            output.push_str("-- Join app migration branches without changing tables.\n");
        } else if self
            .operations
            .iter()
            .all(|op| matches!(op, Change::ColumnMetadata { .. }))
        {
            output.push_str("-- Record column metadata without SQLite DDL.\n");
        } else if self.script.is_empty() {
            output.push_str("-- Record the model label without changing the physical table.\n");
        }
        match self.operations.as_slice() {
            [Change::DropColumn { model, column }] => output.push_str(&format!(
                "-- Permanently discard {}.{column}. Restore from backup to undo.\n",
                self.before.models[model].name
            )),
            [Change::DropTable { model }] => output.push_str(&format!(
                "-- Permanently discard {} and all its rows. Restore from backup to undo.\n",
                self.before.models[model].name
            )),
            _ => {}
        }
        if self.rebuilds() {
            output.push_str(
                "-- Table rewrite on a dedicated connection, foreign_key_check before commit.\n",
            );
        }
        if let Some(link) = self.foreign_key()?.filter(|link| link.adding) {
            output.push_str(&format!(
                "-- Stop if any orphan row is found\n{};\n",
                link.probe()
            ));
        }
        for check in self.checks(Dialect::Sqlite, false)? {
            output.push_str(&check.preview());
        }
        for step in &self.script {
            if !step.values.is_empty() {
                output.push_str(&format!(
                    "-- Bind {}\n",
                    serde_json::to_string(&step.values)?
                ));
            }
            output.push_str(&step.sql);
            output.push_str(";\n");
        }
        Ok(())
    }
}

// Validate every inverse before executing the first one. Forward entries
// borrow the history, while backward entries hold the generated inverses.
struct PathPlan<'a> {
    from: usize,
    to: usize,
    reverse: bool,
    forward: &'a [(Migration, String)],
    inverses: Vec<Migration>,
}

impl PathPlan<'_> {
    fn steps(&self) -> impl Iterator<Item = &Migration> {
        self.inverses
            .iter()
            .chain(self.forward.iter().map(|(entry, _)| entry))
    }

    fn rebuilding(&self) -> bool {
        self.steps().any(Migration::rebuilds)
    }
}

impl History {
    fn path(&self, applied: usize, reverse: bool) -> Result<PathPlan<'_>> {
        let first = self.entries.first().map_or(1, |(entry, _)| entry.id);
        let range = super::squash::steps(first, applied, self.entries.len(), self.target, reverse)?;
        let selected = &self.entries[range.clone()];
        let (to, forward, inverses) = if reverse {
            let inverse = selected
                .iter()
                .rev()
                .map(|(entry, _)| entry.inverse())
                .collect::<Result<Vec<_>>>()?;
            (range.start, &self.entries[..0], inverse)
        } else {
            (range.end, selected, Vec::new())
        };
        Ok(PathPlan {
            from: applied,
            to,
            reverse,
            forward,
            inverses,
        })
    }

    async fn applied(&self, conn: &mut SqliteConnection, rebuilding: bool) -> Result<usize> {
        let (count, schema) = self.installed_schema(conn, rebuilding).await?;
        verify_references(conn, &schema).await?;
        Ok(count)
    }

    pub(super) async fn check_backfill_sqlite(self, conn: &mut SqliteConnection) -> Result<()> {
        // A copy never touches keys. Avoid scanning every child row on each
        // chunk, but still check the full journal and all object definitions.
        let history = self.for_sqlite(conn).await?;
        let (count, _) = history.installed_schema(conn, false).await?;
        if count != history.entries.len() {
            return Err(Error::Schema(
                "apply pending migrations before backfilling".into(),
            ));
        }
        Ok(())
    }

    async fn installed_schema(
        &self,
        conn: &mut SqliteConnection,
        rebuilding: bool,
    ) -> Result<(usize, BTreeMap<String, String>)> {
        self.inspect_catalog(conn, rebuilding, false).await
    }

    async fn inspect_catalog(
        &self,
        conn: &mut SqliteConnection,
        rebuilding: bool,
        baseline: bool,
    ) -> Result<(usize, BTreeMap<String, String>)> {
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
        // Until an explicit rename is applied the old name is still live.
        // Afterwards, a stale table with that name is drift, not a second copy.
        for (entry, _) in &self.entries {
            if let [Change::RenameModel { from, .. } | Change::DropTable { model: from }] =
                entry.operations.as_slice()
            {
                managed.insert(entry.before.models[from].name.to_ascii_lowercase());
            }
        }
        managed.extend(
            self.replacements
                .retired
                .iter()
                .map(|s| s.to_ascii_lowercase()),
        );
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
            if temporary || actual.insert(name.clone(), sql).is_some() {
                return Err(Error::Schema(format!(
                    "unexpected SQLite object {name} on {owner}, inspect its definition before retrying"
                )));
            }
        }
        let mut count = 0;
        if let Some(schema) = actual.get(HISTORY) {
            if baseline {
                return Err(Error::Schema(super::baseline::RECORDED.into()));
            }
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
                if entry.id as i64 != id {
                    return Err(Error::Schema(format!(
                        "migration {id}: unexpected migration order, restore the applied history"
                    )));
                }
                if *expected != digest {
                    return Err(super::checksum_conflict(id, "file", &digest, expected));
                }
                if status != "applied" || steps != entry.step_count() {
                    return Err(Error::Schema(format!(
                        "migration {id}: completion mismatch, verify the recorded steps before retrying"
                    )));
                }
                count += 1;
            }
        }

        let expected = if baseline {
            latest
        } else if count == 0 {
            BTreeMap::new()
        } else {
            self.entries[count - 1].0.after.catalog()?
        };
        // A removed index belongs to its table until the corresponding
        // migration is applied. Compare both sets at the installed version.
        actual.remove(HISTORY);
        for name in expected.keys().chain(actual.keys()) {
            if actual.get(name) != expected.get(name) {
                return Err(Error::Schema(format!(
                    "SQLite schema drift at {name}, inspect the catalog and restore the expected definition before retrying"
                )));
            }
        }
        Ok((count, expected))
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
        let history = history.for_sqlite(&mut tx).await?;
        let applied = history.applied(&mut tx, false).await;
        tx.rollback().await?;
        Ok((history, applied?))
    }

    pub(crate) async fn status(
        &self,
        conn: &mut SqliteConnection,
    ) -> Result<super::MigrationStatus> {
        let (history, applied) = self.inspect(conn).await?;
        let graph = history.graph;
        Ok(super::MigrationStatus::checked(
            history.entries.into_iter().map(|(entry, checksum)| {
                let event = graph
                    .as_ref()
                    .and_then(|source| source.event(entry.id))
                    .cloned();
                (entry.id, checksum, event)
            }),
            applied,
            None,
            history.replacements.installed_apps,
        ))
    }

    pub(crate) async fn plan(&self, conn: &mut SqliteConnection) -> Result<(String, bool)> {
        self.preview_sqlite(conn, false).await
    }

    pub(crate) async fn plan_reverse(&self, conn: &mut SqliteConnection) -> Result<String> {
        Ok(self.preview_sqlite(conn, true).await?.0)
    }

    async fn preview_sqlite(
        &self,
        conn: &mut SqliteConnection,
        reverse: bool,
    ) -> Result<(String, bool)> {
        let (history, applied) = self.inspect(conn).await?;
        let mut output =
            String::from("SQLite BEGIN IMMEDIATE (one writer). Back up before applying.\n");
        let path = history.path(applied, reverse)?;
        let complete = !reverse && path.to == history.entries.len();
        let Some(first) = path.steps().next() else {
            return Ok(("No pending migrations.".into(), complete));
        };
        if let Some((entry, _)) = history.entries.first()
            && entry.id > 1
        {
            output.push_str(&super::squash::notice(entry.id));
        }
        if let Some(target) = history.target {
            output.push_str(&format!("-- Stop at migration {target:06}.\n"));
        } else if reverse {
            output.push_str("-- Revert the last applied migration.\n");
        }
        // Later entries may depend on objects the first entry changes.
        first.preflight(conn).await?;
        if !reverse && let Some(program) = &first.program {
            let db = super::Historical::sqlite(conn, &first.before, &program.models);
            program.check_rows(db).await?;
        }
        if applied == 0 {
            output.push_str(&format!("{CREATE_HISTORY};\n"));
        }
        for entry in path.steps() {
            if let Some(event) = history
                .graph
                .as_ref()
                .and_then(|graph| graph.event(entry.id))
            {
                output.push_str(&format!("-- App migration {event}\n"));
            }
            entry.preview(&mut output, reverse)?;
        }
        Ok((output, complete))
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

    #[cfg(test)]
    pub(crate) async fn apply(&self, conn: &mut SqliteConnection) -> Result<usize> {
        Ok(self.apply_sqlite(conn).await?.0)
    }

    pub(crate) async fn revert(&self, conn: &mut SqliteConnection) -> Result<usize> {
        // A physical revert must still target the tip the caller saw,
        // even when another writer is already reverting that tip.
        let (history, count) = self.inspect(conn).await?;
        let path = history.path(count, true)?;
        Self::relock(&history, conn, &path).await
    }

    pub(crate) async fn apply_sqlite(&self, conn: &mut SqliteConnection) -> Result<(usize, bool)> {
        // Validate disk sources before acquiring the writer. Bind app names
        // to installed positions only under that lock. This includes named
        // unapply, which appends inverse events in the forward direction.
        let checked = self.ready()?;
        let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
        let history = match checked.for_sqlite(&mut tx).await {
            Ok(history) => history,
            Err(err) => return Self::finish(tx, Err(err)).await,
        };
        let path = match history
            .applied(&mut tx, false)
            .await
            .and_then(|count| history.path(count, false))
        {
            Ok(path) => path,
            Err(err) => return Self::finish(tx, Err(err)).await,
        };
        let count = if path.rebuilding() {
            // SQLite ignores foreign_keys changes inside a transaction.
            tx.rollback().await?;
            Box::pin(Self::relock(&history, conn, &path)).await?
        } else {
            let result = Box::pin(Self::execute(&history, &mut tx, false, &path)).await;
            Self::finish(tx, result).await?
        };
        Ok((count, path.to == history.entries.len()))
    }

    async fn relock(
        history: &History,
        conn: &mut SqliteConnection,
        path: &PathPlan<'_>,
    ) -> Result<usize> {
        let rebuild = path.rebuilding();
        if rebuild {
            // DROP TABLE with foreign_keys enabled performs implicit child
            // actions. This dedicated connection is discarded on cancellation.
            sqlx::query("PRAGMA foreign_keys=OFF")
                .execute(&mut *conn)
                .await?;
        }
        let result = Self::resume(history, conn, rebuild, path).await;
        if rebuild {
            sqlx::query("PRAGMA foreign_keys=ON")
                .execute(&mut *conn)
                .await?;
        }
        result
    }

    async fn resume(
        history: &History,
        conn: &mut SqliteConnection,
        rebuild: bool,
        path: &PathPlan<'_>,
    ) -> Result<usize> {
        let mut tx = conn.begin_with("BEGIN IMMEDIATE").await?;
        // applied() rechecks the exact checksums, completion records and
        // physical schema. A shorter valid prefix is still a different
        // schedule: never fill it back up to an old stop.
        let result = match history.applied(&mut tx, rebuild).await {
            Ok(count) if count == path.from => Self::execute(history, &mut tx, rebuild, path).await,
            Ok(_) => Err(Error::Schema(
                "migration state changed while waiting for the SQLite writer. Review migrations status and retry the original command".into(),
            )),
            Err(err) => Err(err),
        };
        Self::finish(tx, result).await
    }

    async fn finish<T>(tx: sqlx::Transaction<'_, sqlx::Sqlite>, result: Result<T>) -> Result<T> {
        match result {
            Ok(value) => {
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
                Ok(value)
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
        path: &PathPlan<'_>,
    ) -> Result<usize> {
        let applied = path.from;
        let reverse = path.reverse;
        if path.to == applied {
            return Ok(0);
        }
        if applied == 0 {
            sqlx::query(CREATE_HISTORY).execute(&mut *conn).await?;
        }
        for entry in path.steps() {
            let checksum = &history.entries[entry.id - history.entries[0].0.id].1;
            entry.preflight(conn).await?;
            if let Some(program) = &entry.program {
                let guards = if rebuild {
                    references::install(conn, &entry.before, &program.models).await?
                } else {
                    Vec::new()
                };
                let db = super::Historical::sqlite(&mut *conn, &entry.before, &program.models);
                program.run(db, reverse).await?;
                // On error the outer rollback also removes the TEMP triggers.
                for name in guards {
                    sqlx::query(AssertSqlSafe(format!("DROP TRIGGER temp.{name}")))
                        .execute(&mut *conn)
                        .await?;
                }
                // A later table rebuild can require foreign_keys=OFF for the
                // entire transaction. Never let a later operation hide a broken link.
                if rebuild
                    && sqlx::query("PRAGMA main.foreign_key_check")
                        .fetch_optional(&mut *conn)
                        .await?
                        .is_some()
                {
                    return Err(Error::Schema(format!(
                        "foreign key check failed in data migration {}",
                        entry.id
                    )));
                }
            }
            for (index, step) in entry.script.iter().enumerate() {
                let mut statement = sqlx::query(AssertSqlSafe(step.sql.as_str()));
                for value in &step.values {
                    statement = statement.bind(value);
                }
                if let Some(reason) = &step.violation {
                    if statement.fetch_optional(&mut *conn).await?.is_some() {
                        return Err(Error::Schema(format!("migration {}: {reason}", entry.id)));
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
            if reverse {
                let removed =
                    sqlx::query("DELETE FROM main.nuages_migrations WHERE id=? AND checksum=?")
                        .bind(entry.id as i64)
                        .bind(checksum)
                        .execute(&mut *conn)
                        .await?;
                if removed.rows_affected() != 1 {
                    return Err(Error::Schema(
                        "migration history changed during revert".into(),
                    ));
                }
                continue;
            }
            entry.record(conn, checksum).await?;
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
        if history.applied(conn, rebuild).await? != path.to {
            return Err(Error::Schema(
                "migration did not reach the expected schema".into(),
            ));
        }
        Ok(applied.abs_diff(path.to))
    }
}
