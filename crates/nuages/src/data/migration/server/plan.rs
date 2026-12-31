//! Compile a verified sequence of logical changes into one engine's DDL.
//! Foreign keys are installed after all referenced tables exist, including
//! cycles. Never translate arbitrary SQLite statements by substituting tokens.
mod account;
mod identity;
pub(super) mod metadata;
mod removal;
mod rename;
#[cfg(feature = "mysql")]
pub(super) use account::Phase;
pub(super) use removal::DroppedColumn;
use std::collections::{BTreeMap, BTreeSet};

use super::super::{
    CheckExpr, HISTORY, History,
    foreign::{Link, supporting_index},
    keys::ConstraintProbe,
    schema::{Change, Column, Table, ident, module_object},
    upgrade::{Edit, MinimumCheck, minimum_checks},
};
use super::digest;
use crate::{
    Error, Result,
    data::{Kind, OnDelete, Revision},
    db::Dialect,
};

const INNODB: &str = " ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin";
const SAVED_KEYS: &str = "nuages_migration_constraints";

#[derive(Clone, Copy)]
enum KeyDirection {
    Apply(usize),
    Revert(usize),
}

// Match the spelling MySQL 8.4 prints in CHECK_CLAUSE so a renamed
// column can be certified after an implicit commit. VARCHAR(p+1) bounds
// the width. A biased ordinal has exactly p+1 digits, starts with 0 or
// 1 and excludes zero, i.e. 0 < ordinal < 2 * 10^p.
pub(super) fn mysql_wide_check(name: &str, precision: u8) -> String {
    let zero = "0".repeat(usize::from(precision) + 1);
    format!(
        "(regexp_like({name},_utf8mb4'^[01][0-9]{{{precision}}}$') and ({name} > _utf8mb4'{zero}'))"
    )
}

const UUID_LENGTH: usize = 36;
const UUID_PATTERN: &str = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";

pub(super) struct Plan {
    pub dialect: Dialect,
    pub batches: Vec<Batch>,
    pub target: Option<usize>,
    pub squashed_apps: Vec<super::super::MigrationId>,
    pub tables: BTreeSet<String>,
}

pub(super) struct Batch {
    pub id: i64,
    pub checksum: String,
    pub ddl_checksum: String,
    pub join: bool,
    pub app: Option<super::super::graph::Event>,
    #[cfg(feature = "postgres")]
    pub annotations: Vec<metadata::Annotation>,
    #[cfg(feature = "mysql")]
    pub created: super::mysql::Created,
    pub minimum_checks: Vec<MinimumCheck>,
    pub steps: Vec<Step>,
    pub owners: Vec<super::super::identity::OwnerMove>,
    pub data: Option<(super::super::DataMigration, super::super::Schema)>,
    pub checks: Vec<ConstraintProbe>,
    pub inverse: Vec<Step>,
    pub inverse_checks: Vec<ConstraintProbe>,
}

impl Batch {
    pub fn reversible(&self) -> bool {
        if self
            .app
            .as_ref()
            .is_some_and(|event| event.undo_of.is_some())
        {
            return false;
        }
        self.join
            || !self.inverse.is_empty()
            || self
                .data
                .as_ref()
                .is_some_and(|(operation, _)| operation.reversible())
    }

    pub fn step_count(&self) -> usize {
        self.steps.len() + usize::from(self.data.is_some())
    }

    pub fn steps(&self, reverse: bool) -> &[Step] {
        if reverse { &self.inverse } else { &self.steps }
    }

    pub fn checks(&self, reverse: bool) -> &[ConstraintProbe] {
        if reverse {
            &self.inverse_checks
        } else {
            &self.checks
        }
    }
}

pub(super) struct Step {
    pub sql: String,
    pub table: String,
    pub target: Target,
    #[cfg(feature = "mysql")]
    pub marker: String,
}

pub(super) enum Target {
    DropTable,
    DropColumn(Box<DroppedColumn>),
    Table(Vec<String>),
    Account(Box<account::Account>),
    Column(String),
    Index(String),
    // InnoDB may retain an FK symbol after its original column is renamed.
    // A new FK can then reuse the index name but needs a separate symbol.
    ForeignIndex {
        index: String,
        symbol: String,
    },
    #[cfg(feature = "mysql")]
    Keys(Box<super::mysql_keys::Alter>),
    #[cfg(feature = "mysql")]
    Move(Box<identity::Move>),
    RenameObject,
    Foreign {
        link: Link,
        #[cfg(feature = "mysql")]
        name: String,
        // None when a supporting index survives (including FK replacement).
        #[cfg(feature = "mysql")]
        index: Option<String>,
        #[cfg(feature = "mysql")]
        parent_key: String,
    },
    Transform {
        edit: Edit,
        column: Column,
        primary: Kind,
        #[cfg(feature = "mysql")]
        renamed_indexes: Vec<(String, String)>,
    },
}

impl Plan {
    pub fn compile(history: History, dialect: Dialect) -> Result<Self> {
        for (entry, _) in &history.entries {
            entry.after.require_engine(dialect)?;
        }
        // Reject the entire history before executing even the first DDL.
        // A non-unique or unconditional index cannot enforce the same rule.
        if dialect == Dialect::MySql
            && let Some(table) = history
                .entries
                .iter()
                .flat_map(|(entry, _)| entry.after.models.values())
                .find(|table| !table.conditional_unique.is_empty())
        {
            return Err(Error::Schema(format!(
                "MySQL does not support conditional unique indexes on {} (unique_if)",
                table.name
            )));
        }
        let mut tables = BTreeSet::from([HISTORY.to_owned()]);
        // Catalog inspection needs every historical name. Validation of
        // CREATE and ALTER requires only objects live at this point in time.
        let mut live = tables.clone();
        tables.extend(history.replacements.retired);
        let mut batches = Vec::new();
        // A v4 RENAME INDEX can rename the supporting MySQL index while
        // leaving the original, explicitly named constraint in place.
        let mut original_names = BTreeMap::new();
        #[cfg(feature = "mysql")]
        let mut origins = super::mysql_keys::IndexOrigins::default();
        let mut names_installed = false;
        for (mut entry, checksum) in history.entries {
            let app = history
                .graph
                .as_ref()
                .and_then(|graph| graph.event(entry.id))
                .cloned();
            let undo_of = app.as_ref().and_then(|event| event.undo_of);
            let moves_names =
                dialect == Dialect::Postgres && moves_inline_names(&entry, undo_of.is_some())?;
            if moves_names && undo_of.is_some() {
                // The inverse is journaled as a forward event. Free names
                // reused by later tables before restoring earlier ones, as
                // on a physical rollback. Keep drops before adds per table.
                entry.operations.reverse();
            }
            let restoring_names = moves_names && undo_of.is_none();
            let schema = &entry.after;
            let mut steps = Vec::new();
            #[cfg(feature = "mysql")]
            let mut created = super::mysql::Created::default();
            let mut foreign_keys = Vec::new();
            let mut inverse = Vec::new();
            let mut undo_keys = Vec::new();
            for op in &entry.operations {
                match op {
                    Change::Data { .. } => continue,
                    Change::ColumnMetadata { model, column } => metadata::change(
                        &mut steps,
                        dialect,
                        &entry.before.models[model],
                        &schema.models[model],
                        column,
                    )?,
                    Change::DropTable { model } => {
                        let old = &entry.before.models[model];
                        if !live.remove(&old.name) {
                            return Err(Error::Schema(format!(
                                "missing target table {}",
                                old.name
                            )));
                        }
                        // Keep the old table in the catalog filter for drift
                        // detection even after it no longer exists.
                        steps.push(removal::table(old, &mut original_names));
                    }
                    Change::DropColumn { model, column } => {
                        steps.push(removal::column(
                            dialect,
                            &entry.before.models[model],
                            column,
                            &mut original_names,
                        )?);
                    }
                    Change::RenameModel { from, to } => {
                        let old = &entry.before.models[from];
                        let new = &entry.after.models[to];
                        if old.name != new.name {
                            // Keep both names visible to the catalog reader,
                            // including a restart on either side of the DDL.
                            validate_name(&new.name, dialect)?;
                            if !live.remove(&old.name) || !live.insert(new.name.clone()) {
                                return Err(Error::Schema(format!(
                                    "cannot rename {} to {}",
                                    old.name, new.name
                                )));
                            }
                            tables.insert(new.name.clone());
                            steps.extend(identity::steps(
                                dialect,
                                schema,
                                old,
                                new,
                                &mut original_names,
                            )?);
                        }
                    }
                    Change::AlterChecks { model, add, remove } => {
                        steps.extend(check_steps(dialect, &schema.models[model], add, remove)?);
                        inverse.extend(check_steps(
                            dialect,
                            &entry.before.models[model],
                            remove,
                            add,
                        )?);
                    }
                    Change::AlterKeys { model, add, remove } => {
                        let before = &entry.before.models[model];
                        let after = &entry.after.models[model];
                        steps.extend(key_steps(
                            dialect,
                            schema,
                            before,
                            after,
                            add,
                            remove,
                            // A compensating event must restore the original
                            // server-assigned name saved at the applied ID.
                            undo_of.map_or(KeyDirection::Apply(entry.id), KeyDirection::Revert),
                        )?);
                        undo_keys.push(key_steps(
                            dialect,
                            &entry.before,
                            after,
                            before,
                            remove,
                            add,
                            KeyDirection::Revert(entry.id),
                        )?);
                    }
                    Change::Transform { model, edits } => {
                        let table = &schema.models[model];
                        if let Some(link) = entry.foreign_key()? {
                            let key = (table.name.clone(), link.column.clone());
                            let previous = &entry.before.models[model];
                            let field = previous.column(&link.column)?;
                            let replacing = link.adding && field.kind.is_ref();
                            // InnoDB with FK checks enabled requires COPY to add
                            // a constraint. Journal ADD before DROP, keeping the
                            // same index and at least one live FK throughout.
                            let retire = if replacing && dialect == Dialect::MySql {
                                let old = Link::new(&entry.before, previous, field, false)?;
                                Some(alter_foreign(
                                    dialect,
                                    schema,
                                    table,
                                    old,
                                    &original_names,
                                    true,
                                )?)
                            } else {
                                None
                            };
                            let step = alter_foreign(
                                dialect,
                                schema,
                                table,
                                link,
                                &original_names,
                                replacing,
                            )?;
                            original_names.remove(&key);
                            #[cfg(feature = "mysql")]
                            if let Target::Foreign { link, name, .. } = &step.target
                                && link.adding
                                && dialect == Dialect::MySql
                                && *name != constraint(&table.name, &link.column)
                            {
                                original_names.insert(key, name.clone());
                            }
                            steps.push(step);
                            steps.extend(retire);
                            continue;
                        }
                        // A composite key can contain several renamed fields.
                        // Each DDL step starts with the previous key names.
                        let mut current = std::borrow::Cow::Borrowed(&entry.before.models[model]);
                        for edit in edits {
                            if let Edit::Rename { from, to } = edit {
                                steps.extend(rename::steps(
                                    dialect, schema, &current, table, from, to,
                                )?);
                                current.to_mut().rename_keys(from, to);
                                if dialect == Dialect::MySql && table.column(to)?.kind.is_ref() {
                                    // InnoDB rewrites member columns and keeps the original FK name.
                                    let name = original_names
                                        .remove(&(table.name.clone(), from.clone()))
                                        .unwrap_or_else(|| constraint(&table.name, from));
                                    original_names.insert((table.name.clone(), to.clone()), name);
                                }
                                continue;
                            }
                            if let Edit::AccountUuid { column } = edit {
                                let name =
                                    original_names.get(&(table.name.clone(), column.clone()));
                                steps.extend(account::steps(
                                    dialect,
                                    &entry.before.models[model],
                                    table,
                                    column,
                                    name,
                                )?);
                                continue;
                            }
                            transform(
                                dialect,
                                &entry.before.models[model],
                                table,
                                edit,
                                &mut steps,
                            )?;
                        }
                    }
                    Change::AddModule { name } | Change::UpgradeModule { name, .. } => {
                        let module = if let Change::UpgradeModule { from, to, .. } = op {
                            super::super::modules::upgrade(name, *from, *to)?
                        } else {
                            schema.modules[name].ddl(name, dialect)?
                        };
                        if module.is_empty() {
                            return Err(Error::Schema(format!("no DDL for module {name}")));
                        }
                        for sql in module {
                            let sql = sql.trim().trim_end_matches(';').trim();
                            let (object, table) = module_object(sql)?;
                            if table {
                                steps.push(Step::new(
                                    dialect,
                                    object,
                                    Target::Table(vec![]),
                                    sql,
                                    "",
                                ));
                            } else {
                                let owner = sql
                                    .split_once(" ON ")
                                    .and_then(|(_, s)| s.split([' ', '(']).next())
                                    .ok_or_else(|| {
                                        Error::Schema(format!("missing owner of index {object}"))
                                    })?;
                                steps.push(Step::new(
                                    dialect,
                                    owner.trim_matches('"'),
                                    Target::Index(object.into()),
                                    sql,
                                    "",
                                ));
                            }
                        }
                    }
                    Change::CreateTable { model } => {
                        let t = &schema.models[model];
                        if dialect == Dialect::MySql {
                            validate_mysql_keys(t)?;
                            #[cfg(feature = "mysql")]
                            for column in &t.columns {
                                created.record(&t.name, column);
                            }
                        }
                        let mut fields = Vec::new();
                        let mut checks = Vec::new();
                        for c in &t.columns {
                            let (mut definition, check) = definition(dialect, t, c)?;
                            metadata::creation(&mut definition, dialect, t, c)?;
                            fields.push(definition);
                            checks.extend(check);
                            if c.kind.is_ref() {
                                foreign_keys.push(foreign(
                                    dialect,
                                    t,
                                    c,
                                    schema.scope_pair(t, c)?,
                                    &mut original_names,
                                )?);
                            }
                        }
                        fields.extend(checks);
                        fields.extend(t.primary_sql());
                        fields.extend(t.unique_sql());
                        fields.extend(t.checks.iter().map(|rule| rule.declaration(t, dialect)));
                        let engine = if dialect == Dialect::MySql {
                            INNODB
                        } else {
                            ""
                        };
                        let sql = format!(
                            "CREATE TABLE {} ({}){engine}",
                            ident(&t.name),
                            fields.join(", ")
                        );
                        let checks = t.checks.iter().map(|c| c.name(t)).collect();
                        steps.push(Step::new(dialect, &t.name, Target::Table(checks), &sql, ""));
                        for column in &t.columns {
                            metadata::created(&mut steps, dialect, t, column);
                        }
                        for (index, sql) in t.index_sql_for(dialect) {
                            // MySQL installs an exact supporting index and FK
                            // atomically. Avoid creating a second copy here.
                            if dialect == Dialect::MySql && foreign_keys.iter().any(|step| {
                                step.table == t.name
                                    && matches!(&step.target, Target::Index(name) | Target::ForeignIndex { index: name, .. } if name==&index)
                            }) {
                                continue;
                            }
                            steps.push(Step::new(dialect, &t.name, Target::Index(index), &sql, ""));
                        }
                    }
                    Change::AddColumn { model, column } => {
                        let t = &schema.models[model];
                        let c = t.column(column)?;
                        if dialect == Dialect::MySql {
                            metadata::preserve_marker(t, c)?;
                            #[cfg(feature = "mysql")]
                            created.record(&t.name, c);
                        }
                        let (definition, check) = definition(dialect, t, c)?;
                        let head =
                            format!("ALTER TABLE {} ADD COLUMN {definition}", ident(&t.name));
                        let tail = check
                            .map(|check| format!(", ADD {check}"))
                            .unwrap_or_default();
                        steps.push(Step::new(
                            dialect,
                            &t.name,
                            Target::Column(column.clone()),
                            &head,
                            &tail,
                        ));
                        metadata::created(&mut steps, dialect, t, c);
                        if c.kind.is_ref() {
                            foreign_keys.push(foreign(
                                dialect,
                                t,
                                c,
                                schema.scope_pair(t, c)?,
                                &mut original_names,
                            )?);
                        }
                    }
                }
            }
            // Index names are schema-wide. A later table may have reused
            // an earlier one's released name. Undo those table groups in
            // reverse while retaining drops-before-adds inside each table.
            // Older, named-only v4 operations keep their original SQL order.
            if restoring_names {
                undo_keys.reverse();
            }
            inverse.extend(undo_keys.into_iter().flatten());
            // A digest can detect swapped constraint names, but cannot
            // reconstruct them. Install a transactional side table only at
            // the first removal, and remove it on that exact inverse.
            if restoring_names && !names_installed {
                names_installed = true;
                steps.insert(0, Step::new(dialect, SAVED_KEYS, Target::Table(vec![]),
                    &format!("CREATE TABLE {SAVED_KEYS} (migration_id BIGINT NOT NULL,
                        table_name TEXT NOT NULL, column_name TEXT NOT NULL, original_name TEXT NOT NULL,
                        PRIMARY KEY (migration_id, table_name, column_name))"), ""));
                inverse.push(Step::new(
                    dialect,
                    SAVED_KEYS,
                    Target::Table(vec![]),
                    &format!("DROP TABLE {SAVED_KEYS}"),
                    "",
                ));
            }
            steps.extend(foreign_keys);
            for step in &steps {
                validate_name(&step.table, dialect)?;
                match &step.target {
                    Target::Table(checks) => {
                        tables.insert(step.table.clone());
                        if !live.insert(step.table.clone()) {
                            return Err(Error::Schema(format!("duplicate table {}", step.table)));
                        }
                        for check in checks {
                            validate_name(check, dialect)?;
                        }
                    }
                    Target::Index(name)
                    | Target::ForeignIndex { index: name, .. }
                    | Target::Column(name) => {
                        validate_name(name, dialect)?;
                        if let Target::ForeignIndex { symbol, .. } = &step.target {
                            validate_name(symbol, dialect)?;
                        }
                        if !live.contains(&step.table) {
                            return Err(Error::Schema(format!(
                                "missing target table {}",
                                step.table
                            )));
                        }
                    }
                    _ => {}
                }
            }
            let owners = entry.owner_moves(dialect);
            let minimum_checks = minimum_checks(&entry)?;
            let checks = entry.checks(dialect, false)?;
            // Forward-only probes are part of the v3 SQL sequence. Earlier
            // v3 edits had none. Reversible files bind both directions below.
            let sql = checks
                .iter()
                .filter(|_| !entry.reversible)
                .map(|c| c.sql.clone())
                .chain(minimum_checks.iter().map(|c| c.sql.clone()))
                .chain(owners.iter().map(|o| o.probe.clone()))
                .chain(steps.iter().flat_map(|s| s.statements(dialect)))
                .chain(owners.iter().filter_map(|o| o.update.clone()))
                .collect::<Vec<_>>();
            let inverse_checks = if entry.reversible {
                entry.checks(dialect, true)?
            } else {
                Vec::new()
            };
            // Preserve the original serialized DDL fingerprint for v1-v3.
            let ddl_checksum = if entry.program.is_some() {
                // Bind the registered operation and its snapshot, with no
                // engine-specific DDL or serialized callback.
                digest(&serde_json::to_vec(&("data-v1", &checksum))?)
            } else if entry.reversible {
                let reverse: Vec<_> = inverse.iter().map(|s| &s.sql).collect();
                let probes: Vec<_> = checks
                    .iter()
                    .chain(&inverse_checks)
                    .map(|c| &c.sql)
                    .collect();
                digest(&serde_json::to_vec(&(sql, reverse, probes))?)
            } else {
                digest(&serde_json::to_vec(&sql)?)
            };
            // Keep the original plan digest. As with retained column
            // comments, resolve the physical index markers for execution
            // and preview only after hashing the portable DDL sequence.
            #[cfg(feature = "mysql")]
            if dialect == Dialect::MySql {
                origins.resolve(entry.id, schema, &mut steps, &mut inverse)?;
            }
            batches.push(Batch {
                data: entry.program.map(|program| (program, entry.before)),
                owners,
                id: entry.id as i64,
                checksum,
                ddl_checksum,
                join: entry.operations.is_empty(),
                app,
                #[cfg(feature = "postgres")]
                annotations: metadata::annotations(schema, dialect),
                #[cfg(feature = "mysql")]
                created,
                minimum_checks,
                steps,
                inverse,
                checks,
                inverse_checks,
            });
        }
        Ok(Self {
            dialect,
            batches,
            target: history.target,
            squashed_apps: history.replacements.installed_apps,
            tables,
        })
    }
}

impl Step {
    pub fn edited_key_kind(&self) -> Option<Kind> {
        match &self.target {
            Target::Account(a) => Some(a.primary),
            Target::Transform { primary, .. } => Some(*primary),
            Target::Foreign { link, .. } => Some(link.primary),
            _ => None,
        }
    }

    pub fn account_probe(&self) -> Option<String> {
        let Target::Account(a) = &self.target else {
            return None;
        };
        (a.phase == account::Phase::Detach)
            .then(|| super::super::account::probe(&self.table, &a.column, &a.public))
    }

    pub fn added_reference(&self) -> Option<&Link> {
        match &self.target {
            Target::Foreign { link, .. } if link.adding => Some(link),
            _ => None,
        }
    }

    pub fn backfill(
        &self,
        dialect: Dialect,
    ) -> Option<(String, String, std::borrow::Cow<'_, str>)> {
        use std::borrow::Cow;
        let Target::Transform { edit, .. } = &self.target else {
            return None;
        };
        // The migration runner binds text. Cast numeric literals to
        // the physical integer type for both the update and its verification.
        let pg = dialect == Dialect::Postgres;
        let numeric = if pg {
            "$1::text::bigint"
        } else {
            "CAST(? AS SIGNED)"
        };
        let (value, parameter) = match edit {
            Edit::Fill { value, .. } => {
                (Cow::Borrowed(value.as_str()), if pg { "$1" } else { "?" })
            }
            Edit::FillBool { value, .. } => {
                (Cow::Borrowed(if *value { "1" } else { "0" }), numeric)
            }
            Edit::FillInteger { value, .. } => (Cow::Owned(value.to_string()), numeric),
            _ => return None,
        };
        let table = ident(&self.table);
        let column = ident(edit.destination());
        let update = format!("UPDATE {table} SET {column}={parameter} WHERE {column} IS NULL");
        let check = format!(
            "SELECT 1 FROM {table} WHERE {column} IS NULL OR {column}<>{parameter} LIMIT 1"
        );
        Some((update, check, value))
    }

    // Reuse exactly the same row expression for filling and verification.
    // Identifiers here come from both validated storage snapshots.
    pub fn row_copy(&self, dialect: Dialect) -> Option<(String, String)> {
        if let Target::Account(account) = &self.target {
            return account.copy(&self.table, dialect);
        }
        let Target::Transform {
            edit: Edit::Copy { from, to },
            column,
            ..
        } = &self.target
        else {
            return None;
        };
        let table = ident(&self.table);
        let source = ident(from);
        let target = ident(to);
        let expression = super::super::upgrade::copy_expression(dialect, from, column.kind);
        let update = format!("UPDATE {table} SET {target}={expression} WHERE {target} IS NULL");
        let check = format!(
            "SELECT id FROM {table} WHERE {source} IS NULL OR {target} IS NULL OR {target}<>{expression} LIMIT 1"
        );
        Some((update, check))
    }

    pub fn verify_copy(&self, migration: i64, mismatch: Option<crate::db::Row>) -> Result<()> {
        let Some(row) = mismatch else { return Ok(()) };
        if let Target::Account(account) = &self.target {
            let id = super::super::diagnostic_id(&row, 0, account.primary)?;
            return Err(Error::Schema(format!(
                "migration {migration}: missing or inconsistent prepared UUID on {}.{} at row {id}. Reconcile the original account before resuming",
                self.table, account.column
            )));
        }
        let Target::Transform {
            edit: Edit::Copy { from, to },
            primary,
            ..
        } = &self.target
        else {
            return Err(Error::Internal);
        };
        let id = super::super::diagnostic_id(&row, 0, *primary)?;
        Err(Error::Schema(format!(
            "migration {migration} found a row copy mismatch on {} at id {id}. Reconcile {from} and {to} before retrying",
            self.table
        )))
    }

    pub fn statements(&self, dialect: Dialect) -> impl Iterator<Item = String> {
        self.added_reference()
            .map(Link::probe)
            .into_iter()
            .chain(self.account_probe())
            .chain(
                self.backfill(dialect)
                    .into_iter()
                    .flat_map(|(update, check, _)| [update, check]),
            )
            .chain(
                self.row_copy(dialect)
                    .into_iter()
                    .flat_map(|(update, check)| [update, check]),
            )
            .chain(std::iter::once(self.sql.clone()))
    }

    fn new(dialect: Dialect, table: &str, target: Target, head: &str, tail: &str) -> Self {
        // MySQL atomically installs this marker with its DDL. It allows a
        // restart to tell a completed operation from a same-name collision.
        let marker = if dialect == Dialect::MySql {
            format!("nuages:{}", digest(format!("{head}{tail}").as_bytes()))
        } else {
            String::new()
        };
        let comment = if marker.is_empty() {
            String::new()
        } else {
            format!(" COMMENT '{marker}'")
        };
        Self {
            table: table.into(),
            target,
            sql: format!("{head}{comment}{tail}"),
            #[cfg(feature = "mysql")]
            marker,
        }
    }
}

fn validate_name(name: &str, dialect: Dialect) -> Result<()> {
    let max = if dialect == Dialect::Postgres { 63 } else { 64 };
    if name.is_empty()
        || name.len() > max
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::Schema(format!(
            "invalid identifier for {dialect:?}: {name} (at most {max} ASCII bytes)"
        )));
    }
    Ok(())
}

pub(super) fn constraint(table: &str, column: &str) -> String {
    let hash = digest(format!("{table}.{column}").as_bytes());
    format!("nuages_{}", &hash[..32])
}

// InnoDB indexes are limited by total key bytes, including all leading
// organization and relation columns. Never replace a key with a prefix.
pub(super) fn validate_mysql_keys(table: &Table) -> Result<()> {
    for key in table.keys() {
        let mut width = 0usize;
        for name in key {
            let column = table.column(name)?;
            let bytes = match column.kind {
                Kind::Text => column
                    .max_len
                    .and_then(|n| n.checked_mul(4))
                    .ok_or_else(|| {
                        Error::Schema(format!(
                            "MySQL indexed text needs a bounded max_len on {}.{name}",
                            table.name
                        ))
                    })?,
                Kind::UuidKey | Kind::UuidRef => UUID_LENGTH * 4,
                Kind::WideDecimal { precision, scale } | Kind::Decimal { precision, scale }
                    if column.native =>
                {
                    // MySQL 8.4 storage-requirements.html: integer and
                    // fractional digits are packed separately.
                    let packed = |digits: u8| {
                        usize::from(digits / 9) * 4 + usize::from(digits % 9).div_ceil(2)
                    };
                    let whole = precision.checked_sub(scale).ok_or_else(|| {
                        Error::Schema(format!("invalid precision for {}.{name}", table.name))
                    })?;
                    packed(whole) + packed(scale)
                }
                Kind::WideDecimal { precision, .. } => (usize::from(precision) + 1) * 4,
                Kind::Bool if column.native => 1,
                Kind::Date if column.native => 3,
                Kind::LocalTime if column.native => 6,
                _ => 8,
            };
            width = width.saturating_add(bytes);
        }
        if width > 3072 || key.len() > 16 {
            return Err(Error::Schema(format!(
                "MySQL key {}({}) exceeds 3072 bytes or 16 columns",
                table.name,
                key.join(", ")
            )));
        }
    }
    Ok(())
}

pub(super) fn definition(
    dialect: Dialect,
    t: &Table,
    c: &Column,
) -> Result<(String, Option<String>)> {
    let (mut definition, check) = column_definition(dialect, t, c)?;
    if c.unique && !c.kind.is_key() && !c.kind.is_ref() {
        definition.push_str(" UNIQUE");
    }
    Ok((definition, check))
}

// MODIFY COLUMN must use the indexed type but leave the actual UNIQUE to
// the explicitly named key edit in the same MySQL ALTER TABLE statement.
pub(super) fn column_definition(
    dialect: Dialect,
    t: &Table,
    c: &Column,
) -> Result<(String, Option<String>)> {
    validate_name(&c.name, dialect)?;
    let name = ident(&c.name);
    let mysql = dialect == Dialect::MySql;
    let mut checks = Vec::new();
    let ty = match c.kind {
        Kind::Bool if c.native => {
            if mysql {
                checks.push(format!("{name} IN (0, 1)"));
                "TINYINT(1)".into()
            } else {
                "BOOLEAN".into()
            }
        }
        Kind::Date if c.native => {
            checks.push(if mysql {
                format!("YEAR({name}) >= 1000")
            } else {
                format!("{name} BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'")
            });
            "DATE".into()
        }
        Kind::LocalTime if c.native => {
            // MySQL TIME is also a signed duration. A decimal clock retains
            // the fractional sign on e.g. -00:00:00.000001.
            checks.push(if mysql {
                format!("CAST({name} AS DECIMAL(13,6)) BETWEEN 0 AND 235959.999999")
            } else {
                format!("{name} < TIME '24:00:00'")
            });
            "TIME(6)".into()
        }
        Kind::UtcDateTime if c.native => {
            if mysql {
                checks.push(format!("YEAR({name}) >= 1000"));
                "DATETIME(6)".into()
            } else {
                checks.push(format!("{name} BETWEEN TIMESTAMPTZ '0001-01-01 00:00:00+00' AND TIMESTAMPTZ '9999-12-31 23:59:59.999999+00'"));
                "TIMESTAMPTZ(6)".into()
            }
        }
        Kind::WideDecimal { precision, scale } if c.native => {
            if mysql && scale > 30 {
                return Err(Error::Schema(format!(
                    "{}.{} exceeds MySQL native DECIMAL scale 30",
                    t.name, c.name
                )));
            }
            if !mysql {
                checks.push(format!("{name} <> CAST('NaN' AS NUMERIC)"));
            }
            format!("DECIMAL({precision},{scale})")
        }
        Kind::WideDecimal { precision, scale } => {
            let width = usize::from(precision) + 1;
            let limit = (crate::data::wide::offset(precision, scale)? as u128) * 2;
            let zero = "0".repeat(width);
            if mysql {
                checks.push(mysql_wide_check(&name, precision));
                format!("VARCHAR({width}) COLLATE utf8mb4_0900_bin")
            } else {
                checks.push(format!(
                    "{name} ~ '^[0-9]{{{width}}}$' AND {name} > '{zero}' AND {name} < '{limit}'"
                ));
                "TEXT COLLATE \"C\"".into()
            }
        }
        Kind::Decimal { precision, scale } if c.native => {
            if mysql {
                format!("DECIMAL({precision},{scale})")
            } else {
                checks.push(format!("{name} <> CAST('NaN' AS NUMERIC)"));
                format!("NUMERIC({precision},{scale})")
            }
        }
        // MySQL forbids CHECK on AUTO_INCREMENT. The ORM never binds an
        // explicit key and rejects nonpositive values when decoding rows.
        Kind::Key if mysql => "BIGINT AUTO_INCREMENT PRIMARY KEY".into(),
        Kind::Key => {
            checks.push(format!("{name} > 0"));
            "BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY".into()
        }
        Kind::UuidKey if c.native && !mysql => "UUID PRIMARY KEY".into(),
        Kind::UuidRef if c.native && !mysql => "UUID".into(),
        Kind::UuidKey | Kind::UuidRef => {
            let mut storage = if mysql {
                // MySQL disallows CHECK on columns with cascading referential
                // actions. The binary FK matches a checked parent key exactly.
                if c.kind == Kind::UuidKey {
                    checks.push(format!(
                        "CHAR_LENGTH({name}) = {UUID_LENGTH} AND REGEXP_LIKE({name}, '{UUID_PATTERN}', 'c')"
                    ));
                }
                format!("VARCHAR({UUID_LENGTH}) COLLATE utf8mb4_0900_bin")
            } else {
                checks.push(format!(
                    "CHAR_LENGTH({name}) = {UUID_LENGTH} AND {name} ~ '{UUID_PATTERN}'"
                ));
                String::from("TEXT COLLATE \"C\"")
            };
            if c.kind == Kind::UuidKey {
                storage.push_str(" PRIMARY KEY");
            }
            storage
        }
        Kind::Revision => {
            checks.push(format!("{name} BETWEEN 1 AND {}", Revision::MAX));
            "BIGINT DEFAULT 1".into()
        }
        Kind::Bool => {
            checks.push(format!("{name} IN (0, 1)"));
            "BIGINT".into()
        }
        Kind::Integer => {
            if let Some(min) = c.min {
                checks.push(format!("{name} >= {min}"));
            }
            "BIGINT".into()
        }
        Kind::Date | Kind::LocalTime | Kind::UtcDateTime | Kind::Decimal { .. } => {
            let (min, max) = c.kind.encoded_range()?;
            // MySQL serializes a negative literal differently after another
            // ALTER on the same table. Keep the catalog fingerprint stable.
            // DECIMAL addition is exact even at the ends of the BIGINT range.
            if mysql && min < 0 {
                checks.push(format!(
                    "{name} + CAST({} AS DECIMAL(20,0)) >= 0 AND {name} <= {max}",
                    min.unsigned_abs()
                ));
            } else {
                checks.push(format!("{name} BETWEEN {min} AND {max}"));
            }
            "BIGINT".into()
        }
        Kind::Ref => "BIGINT".into(),
        Kind::Pg(pg) => {
            use crate::data::PgType;
            if dialect != Dialect::Postgres || !c.native {
                return Err(Error::Schema(
                    crate::data::postgres::REQUIRES_POSTGRES.into(),
                ));
            }
            if !pg.range() {
                // PostgreSQL will otherwise accept NULL elements, multiple
                // dimensions and arrays with arbitrary lower bounds. Check
                // shape before calling the one-dimensional array_position.
                checks.push(format!("CASE WHEN array_ndims({name}) > 1 THEN FALSE ELSE coalesce(array_lower({name}, 1), 1) = 1 AND array_position({name}, NULL) IS NULL END"));
            }
            if pg == PgType::DateArray {
                checks.push(format!(
                    "DATE '0001-01-01' <= ALL({name}) AND DATE '9999-12-31' >= ALL({name})"
                ));
            }
            if pg == PgType::DateRange {
                for bound in ["lower", "upper"] {
                    checks.push(format!(
                        "{bound}({name}) BETWEEN DATE '0001-01-01' AND DATE '9999-12-31'"
                    ));
                }
            }
            if pg == PgType::TextArray {
                r#"text[] COLLATE "C""#.into()
            } else {
                pg.sql_type().into()
            }
        }
        Kind::Binary if mysql => "LONGBLOB".into(),
        Kind::Binary => "BYTEA".into(),
        Kind::Float if mysql => "DOUBLE".into(),
        Kind::Float => {
            checks.push(format!("{name} BETWEEN '-1.7976931348623157e308'::float8 AND '1.7976931348623157e308'::float8"));
            "DOUBLE PRECISION".into()
        }
        Kind::Document if c.native && mysql => "JSON".into(),
        Kind::Document if c.native => "JSONB".into(),
        // Keep the document text. Native JSON columns can normalize numbers
        // or reject otherwise valid values (including escaped NUL).
        Kind::Document if mysql => "LONGTEXT COLLATE utf8mb4_0900_bin".into(),
        Kind::Document => "TEXT COLLATE \"C\"".into(),
        Kind::Text => {
            if let Some(n) = c.max_len {
                checks.push(format!("CHAR_LENGTH({name}) <= {n}"));
            }
            if mysql {
                checks.push(format!("INSTR({name}, X'00') = 0"));
                if c.unique || t.keys().any(|key| key.contains(&c.name)) {
                    // The full utf8mb4 key must fit InnoDB's 3072-byte index.
                    // A prefix index would change the meaning of equality.
                    let n = c.max_len.filter(|n| *n <= 768).ok_or_else(|| {
                        Error::Schema(format!(
                            "MySQL needs max_len <= 768 for a full unique utf8mb4 index on {}.{}",
                            t.name, c.name
                        ))
                    })?;
                    format!("VARCHAR({n}) COLLATE utf8mb4_0900_bin")
                } else {
                    "LONGTEXT COLLATE utf8mb4_0900_bin".into()
                }
            } else {
                "TEXT COLLATE \"C\"".into()
            }
        }
    };
    let mut definition = format!("{name} {ty}");
    if let Some(expr) = &c.generated {
        definition.push_str(&format!(" GENERATED ALWAYS AS {} STORED", expr.sql()));
    }
    if !c.nullable && !c.kind.is_key() {
        definition.push_str(" NOT NULL");
    }
    if let Some(value) = c.default_sql(dialect) {
        definition.push_str(" DEFAULT ");
        definition.push_str(&value);
    }
    let check = (!checks.is_empty()).then(|| {
        // PostgreSQL requires distinct names for this column's FK and CHECK.
        let key = if c.kind == Kind::UuidRef {
            constraint(&t.name, &format!("{}.format", c.name))
        } else {
            constraint(&t.name, &c.name)
        };
        format!(
            "CONSTRAINT {} CHECK ({})",
            ident(&key),
            checks.join(" AND ")
        )
    });
    Ok((definition, check))
}

fn foreign_columns(field: &str, scope: Option<(&str, &str)>) -> (String, String) {
    match scope {
        Some((src, dst)) => (
            format!("{}, {field}", ident(src)),
            format!("{}, id", ident(dst)),
        ),
        None => (field.into(), "id".into()),
    }
}

fn supporting_key<'a>(
    dialect: Dialect,
    t: &'a Table,
    c: &Column,
    scope: Option<(&str, &str)>,
) -> Option<&'a Vec<String>> {
    t.indexes.iter().find(|key| {
        if dialect != Dialect::MySql || c.unique {
            return false;
        }
        match (scope, key.as_slice()) {
            (Some((local, _)), [scope, name]) => scope == local && name == &c.name,
            (None, [name]) => name == &c.name,
            _ => false,
        }
    })
}

type ForeignNames = BTreeMap<(String, String), String>;

// MySQL constraint symbols are schema-wide. Keep every previously valid
// statement unchanged. Only retained symbols can occupy another column's
// generated name. Suffixes cannot coincide with an unsuffixed generated hash.
fn available_symbol(names: &ForeignNames, preferred: &str) -> String {
    let mut symbol = preferred.to_owned();
    for suffix in 1..=names.len() {
        if !names.values().any(|name| *name == symbol) {
            break;
        }
        symbol = format!("{preferred}_{suffix}");
    }
    symbol
}

fn foreign(
    dialect: Dialect,
    t: &Table,
    c: &Column,
    scope: Option<(&str, &str)>,
    names: &mut ForeignNames,
) -> Result<Step> {
    let target = c
        .target
        .as_deref()
        .ok_or_else(|| Error::Schema(format!("missing target of {}.{}", t.name, c.name)))?;
    validate_name(target, dialect)?;
    let delete = match c.on_delete {
        Some(OnDelete::Restrict) => "RESTRICT",
        Some(OnDelete::Cascade) => "CASCADE",
        Some(OnDelete::SetNull) if c.nullable => "SET NULL",
        _ => {
            return Err(Error::Schema(format!(
                "invalid on_delete for {}.{}",
                t.name, c.name
            )));
        }
    };
    let supporting = supporting_key(dialect, t, c, scope);
    let implicit = constraint(&t.name, &c.name);
    let key = supporting.map_or_else(|| implicit.clone(), |key| t.index_name(key));
    let symbol = available_symbol(names, &key);
    if symbol != implicit {
        names.insert((t.name.clone(), c.name.clone()), symbol.clone());
    }
    let name = ident(&key);
    let field = ident(&c.name);
    let table = ident(&t.name);
    let (source, parent) = foreign_columns(&field, scope);
    let fk = format!(
        "ADD CONSTRAINT {} FOREIGN KEY ({source}) REFERENCES {} ({parent}) ON DELETE {delete}",
        ident(&symbol),
        ident(target)
    );
    let (head, tail) = if dialect == Dialect::MySql {
        let unique = if c.unique { "UNIQUE " } else { "" };
        (
            format!("ALTER TABLE {table} ADD {unique}INDEX {name} ({source})"),
            format!(", {fk}"),
        )
    } else {
        let unique = if c.unique {
            format!(", ADD UNIQUE ({field})")
        } else {
            String::new()
        };
        (format!("ALTER TABLE {table} {fk}{unique}"), String::new())
    };
    let target = if symbol == key {
        Target::Index(key)
    } else {
        Target::ForeignIndex { index: key, symbol }
    };
    Ok(Step::new(dialect, &t.name, target, &head, &tail))
}

fn alter_foreign(
    dialect: Dialect,
    schema: &super::super::Schema,
    t: &Table,
    link: Link,
    names: &ForeignNames,
    replacing: bool,
) -> Result<Step> {
    let table = ident(&t.name);
    let column = t.column(&link.column)?;
    let scope = link
        .scope
        .as_ref()
        .map(|(local, remote)| (local.as_str(), remote.as_str()));
    let (source, target) = foreign_columns(&ident(&link.column), scope);
    let parent = schema.table(&link.parent).ok_or(Error::Internal)?;

    let support = t
        .indexes
        .iter()
        .find(|key| dialect == Dialect::MySql && supporting_index(t, &link.column, key));
    let implicit = constraint(&t.name, &link.column);
    let name = if link.adding {
        let preferred = if replacing && dialect == Dialect::MySql {
            // The old symbol still exists until the following journaled step.
            constraint(&t.name, &format!("{}.to.{}", link.column, link.parent))
        } else {
            support.map_or_else(|| implicit.clone(), |key| t.index_name(key))
        };
        available_symbol(names, &preferred)
    } else {
        names
            .get(&(t.name.clone(), link.column.clone()))
            .unwrap_or(&implicit)
            .clone()
    };
    let index = (!replacing && support.is_none()).then_some(implicit);
    let fk = ident(&name);
    let add = format!(
        "ADD CONSTRAINT {fk} FOREIGN KEY ({source}) REFERENCES {} ({target}) ON DELETE RESTRICT",
        ident(&parent.name)
    );
    let (head, tail) = if dialect == Dialect::MySql {
        metadata::preserve_marker(t, column)?;
        // Stamp the unchanged column in the same atomic ALTER. A dropped
        // constraint cannot carry its own completion marker.
        let definition = definition(dialect, t, column)?.0;
        if link.adding {
            let create = index
                .as_ref()
                .map(|key| format!(", ADD INDEX {} ({source})", ident(key)))
                .unwrap_or_default();
            (
                format!("ALTER TABLE {table} MODIFY COLUMN {definition}"),
                format!("{create}, {add}"),
            )
        } else {
            let remove = index
                .as_ref()
                .map(|key| format!(", DROP INDEX {}", ident(key)))
                .unwrap_or_default();
            (
                format!(
                    "ALTER TABLE {table} DROP FOREIGN KEY {fk}{remove}, MODIFY COLUMN {definition}"
                ),
                String::new(),
            )
        }
    } else {
        let action = if replacing {
            format!("DROP CONSTRAINT {fk}, {add}")
        } else if link.adding {
            add
        } else {
            format!("DROP CONSTRAINT {fk}")
        };
        (format!("ALTER TABLE {table} {action}"), String::new())
    };
    let target = Target::Foreign {
        #[cfg(feature = "mysql")]
        parent_key: link
            .scope
            .as_ref()
            .map(|(_, remote)| parent.key_name("uq", &[remote.clone(), "id".into()]))
            .unwrap_or_else(|| "PRIMARY".into()),
        link,
        #[cfg(feature = "mysql")]
        name,
        #[cfg(feature = "mysql")]
        index,
    };
    Ok(Step::new(dialect, &t.name, target, &head, &tail))
}

fn transform(
    dialect: Dialect,
    before: &Table,
    t: &Table,
    edit: &Edit,
    steps: &mut Vec<Step>,
) -> Result<()> {
    let table = ident(&t.name);
    let column = t.column(edit.destination())?;
    if dialect == Dialect::MySql {
        metadata::preserve_marker(t, column)?;
    }
    let new = ident(&column.name);
    let target = Target::Transform {
        edit: edit.clone(),
        column: column.clone(),
        primary: t.scalar_id()?.kind,
        #[cfg(feature = "mysql")]
        renamed_indexes: Vec::new(),
    };
    let (definition, check) = definition(dialect, t, column)?;
    let tail = check
        .as_ref()
        .map(|c| format!(", ADD {c}"))
        .unwrap_or_default();
    match edit {
        Edit::AccountUuid { .. } | Edit::ForeignKey { .. } | Edit::Rename { .. } => {
            return Err(Error::Internal);
        }
        Edit::Narrow { field }
            if dialect == Dialect::Postgres && before.column(field)?.max_len.is_none() =>
        {
            // Unbounded PostgreSQL text has no generated length CHECK to drop.
            let head = format!("ALTER TABLE {table} ADD {}", check.ok_or(Error::Internal)?);
            steps.push(Step::new(dialect, &t.name, target, &head, ""));
        }
        Edit::Widen { field } | Edit::Narrow { field } | Edit::Precision { field } => {
            let previous = ident(&constraint(&t.name, field));
            let head = if dialect == Dialect::Postgres {
                format!("ALTER TABLE {table} DROP CONSTRAINT {previous}")
            } else {
                // Keep the recovery marker and the replacement CHECK in one DDL.
                format!("ALTER TABLE {table} DROP CHECK {previous}, MODIFY COLUMN {definition}")
            };
            steps.push(Step::new(dialect, &t.name, target, &head, &tail));
        }
        Edit::Fill { field, .. }
        | Edit::FillBool { field, .. }
        | Edit::FillInteger { field, .. }
        | Edit::Copy { to: field, .. } => {
            let pg = dialect == Dialect::Postgres;
            let ty = match column.kind {
                Kind::Bool | Kind::Integer => "BIGINT",
                _ if pg => "TEXT COLLATE \"C\"",
                _ => "LONGTEXT COLLATE utf8mb4_0900_bin",
            };
            let algorithm = if pg { "" } else { ", ALGORITHM=INSTANT" };
            let add = format!("ALTER TABLE {table} ADD COLUMN {new} {ty}");
            steps.push(Step::new(
                dialect,
                &t.name,
                Target::Column(field.clone()),
                &add,
                algorithm,
            ));
            let enforce = if pg {
                let mut sql = format!("ALTER TABLE {table} ALTER COLUMN {new} SET NOT NULL");
                if let Some(value) = column.default_sql(dialect) {
                    sql.push_str(&format!(", ALTER COLUMN {new} SET DEFAULT {value}"));
                }
                sql
            } else {
                format!("ALTER TABLE {table} MODIFY COLUMN {definition}")
            };
            steps.push(Step::new(dialect, &t.name, target, &enforce, &tail));
            metadata::created(steps, dialect, t, column);
        }
        Edit::BoolDefault { .. } | Edit::LiteralDefault { .. } if dialect == Dialect::Postgres => {
            let operation = match column.default_sql(dialect) {
                Some(value) => format!("SET DEFAULT {value}"),
                None => "DROP DEFAULT".into(),
            };
            let head = format!("ALTER TABLE {table} ALTER COLUMN {new} {operation}");
            steps.push(Step::new(dialect, &t.name, target, &head, ""));
        }
        Edit::Nullability { .. } if dialect == Dialect::Postgres => {
            let action = if column.nullable { "DROP" } else { "SET" };
            let sql = format!("ALTER TABLE {table} ALTER COLUMN {new} {action} NOT NULL");
            steps.push(Step::new(dialect, &t.name, target, &sql, ""));
        }
        Edit::Minimum { field }
        | Edit::BoolDefault { field }
        | Edit::Nullability { field }
        | Edit::LiteralDefault { field }
        | Edit::FromUnits { field }
        | Edit::ToUnits { field } => {
            let previous = before.column(field)?;
            // All editable fields here except an unbounded i64 have a
            // generated CHECK. Restoring raw units removes that bound.
            let drop = column_definition(dialect, before, previous)?.1.is_some();
            let name = ident(&constraint(&t.name, field));
            let mut head = format!("ALTER TABLE {table} ");
            if dialect == Dialect::MySql {
                if drop {
                    head.push_str(&format!("DROP CHECK {name}, "));
                }
                // Reinstall the column marker, default and check atomically.
                head.push_str(&format!("MODIFY COLUMN {definition}"));
                steps.push(Step::new(dialect, &t.name, target, &head, &tail));
            } else if drop {
                head.push_str(&format!("DROP CONSTRAINT {name}"));
                steps.push(Step::new(dialect, &t.name, target, &head, &tail));
            } else {
                let check = check.ok_or(Error::Internal)?;
                head.push_str(&format!("ADD {check}"));
                steps.push(Step::new(dialect, &t.name, target, &head, ""));
            }
        }
    }
    Ok(())
}

fn moves_inline_names(entry: &super::super::Migration, undo: bool) -> Result<bool> {
    for op in &entry.operations {
        if let Change::AlterKeys { model, add, remove } = op {
            // A recorded removal becomes an addition in a compensating event.
            for key in if undo { add } else { remove } {
                if key
                    .inline_column(&entry.before.models[model], &entry.after.models[model])?
                    .is_some()
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

// PostgreSQL assigns inline constraints names, truncating or suffixing
// them on collisions. Resolve the single unique constraint by relation and
// attribute number while holding the table lock. The server quotes the name.
fn postgres_column_unique(
    table: &str,
    column: &str,
    adding: bool,
    direction: KeyDirection,
) -> Result<String> {
    validate_name(table, Dialect::Postgres)?;
    validate_name(column, Dialect::Postgres)?;
    if adding {
        if let KeyDirection::Revert(id) = direction {
            return Ok(format!(
        "DO $nuages$
DECLARE saved_name text;
BEGIN
    DELETE FROM {SAVED_KEYS} WHERE migration_id={id} AND table_name='{table}' AND column_name='{column}'
    RETURNING original_name INTO STRICT saved_name;
    EXECUTE pg_catalog.format('ALTER TABLE %I.%I ADD CONSTRAINT %I UNIQUE (%I)',current_schema(),'{table}',saved_name,'{column}');
END;
$nuages$"
            ));
        }
        return Ok(format!(
            "ALTER TABLE {} ADD UNIQUE ({})",
            ident(table),
            ident(column)
        ));
    }
    let remember = match direction {
        KeyDirection::Apply(id) => format!(
            "INSERT INTO {SAVED_KEYS} (migration_id,table_name,column_name,original_name) VALUES ({id},'{table}','{column}',constraint_name);"
        ),
        KeyDirection::Revert(_) => String::new(),
    };
    Ok(format!(
        "DO $nuages$
DECLARE constraint_name text;
BEGIN
    SELECT c.conname INTO STRICT constraint_name
    FROM pg_catalog.pg_constraint c
    JOIN pg_catalog.pg_attribute a ON a.attrelid=c.conrelid
    WHERE c.conrelid=pg_catalog.to_regclass(pg_catalog.format('%I.%I',current_schema(),'{table}'))
      AND c.contype='u' AND c.conkey=ARRAY[a.attnum] AND a.attname='{column}';
    {remember}
    EXECUTE pg_catalog.format('ALTER TABLE %I.%I DROP CONSTRAINT %I',current_schema(),'{table}',constraint_name);
END;
$nuages$"
    ))
}

fn check_steps(
    dialect: Dialect,
    table: &Table,
    add: &[CheckExpr],
    remove: &[CheckExpr],
) -> Result<Vec<Step>> {
    #[cfg(feature = "mysql")]
    if dialect == Dialect::MySql {
        return Ok(vec![super::mysql_keys::compile_checks(table, add, remove)?]);
    }
    let mut steps = Vec::new();
    for (adding, rules) in [(false, remove), (true, add)] {
        for rule in rules {
            let name = rule.name(table);
            let action = if adding {
                format!("ADD {}", rule.declaration(table, dialect))
            } else {
                format!("DROP CONSTRAINT {}", ident(&name))
            };
            let sql = format!("ALTER TABLE {} {action}", ident(&table.name));
            steps.push(Step::new(
                dialect,
                &table.name,
                Target::Index(name),
                &sql,
                "",
            ));
        }
    }
    Ok(steps)
}

fn key_steps(
    dialect: Dialect,
    schema: &super::super::Schema,
    before: &Table,
    after: &Table,
    add: &[super::super::keys::Key],
    remove: &[super::super::keys::Key],
    direction: KeyDirection,
) -> Result<Vec<Step>> {
    use super::super::schema::column_list;
    #[cfg(feature = "mysql")]
    if dialect == Dialect::MySql {
        return Ok(vec![super::mysql_keys::compile(
            schema, before, after, add, remove,
        )?]);
    }
    let _ = schema;
    let table = ident(&after.name);
    let mut steps = Vec::new();
    for (adding, keys) in [(false, remove), (true, add)] {
        for key in keys {
            if let Some(column) = key.inline_column(before, after)? {
                let sql = postgres_column_unique(&after.name, column, adding, direction)?;
                steps.push(Step::new(
                    dialect,
                    &after.name,
                    Target::Column(column.into()),
                    &sql,
                    "",
                ));
                continue;
            }
            let name = key.name(after);
            let quoted = ident(&name);
            let columns = column_list(&key.columns);
            let sql = match (adding, key.table_unique()) {
                (true, false) if key.predicate.is_some() => {
                    after
                        .index_sql_for(dialect)
                        .find(|(n, _)| *n == name)
                        .ok_or(Error::Internal)?
                        .1
                }
                (true, true) => {
                    format!("ALTER TABLE {table} ADD CONSTRAINT {quoted} UNIQUE ({columns})")
                }
                (true, false) => format!(
                    "CREATE INDEX {quoted} ON {table} ({columns}){}",
                    after.index_placement(&key.columns, dialect)
                ),
                (false, true) => format!("ALTER TABLE {table} DROP CONSTRAINT {quoted}"),
                (false, false) => format!("DROP INDEX {quoted}"),
            };
            steps.push(Step::new(
                dialect,
                &after.name,
                Target::Index(name),
                &sql,
                "",
            ));
        }
    }
    Ok(steps)
}
