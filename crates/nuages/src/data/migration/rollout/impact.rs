//! Offline effects of the verified forward path. Never serialize a statement,
//! bound value, callback or database URL as part of an impact report.
use super::{Change, Dialect, Error, Migration, Result, RolloutStage};
use crate::data::migration::{Table, upgrade::Edit};
use serde::Serialize;
use std::collections::BTreeSet;

/// Possible costs, not observed lock modes, estimates or online guarantees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MigrationRisk {
    SqliteWriter,
    PostgresTableLock,
    PostgresIndexBlocksWrites,
    PostgresPossibleTableRewrite,
    #[serde(rename = "mysql_metadata_lock")]
    MySqlMetadataLock,
    #[serde(rename = "mysql_ddl_commit")]
    MySqlDdlCommit,
    #[serde(rename = "mysql_possible_table_copy")]
    MySqlPossibleTableCopy,
    IndexChange,
    ConstraintValidation,
    ExistingRowUpdate,
    DataProgram,
    DestructiveChange,
}

/// Effects of one logical migration, including physical names at that point
/// in history. See [super::RolloutStep] for reversibility and stage.
#[derive(Debug, Clone, Default, Serialize)]
#[non_exhaustive]
pub struct MigrationImpact {
    /// Engine completion units, not SQL statement counts or time estimates.
    pub engine_steps: usize,
    /// Direct targets, including the allowed models of a data handler.
    pub tables: BTreeSet<String>,
    /// Related tables to review, e.g. both parents of a retargeted FK.
    pub related_tables: BTreeSet<String>,
    /// Tables explicitly copied by the SQLite migration compiler.
    pub rebuilt_tables: BTreeSet<String>,
    pub risks: BTreeSet<MigrationRisk>,
    /// Operational reminders. Use the typed risks and stage for automation.
    pub coordination: BTreeSet<&'static str>,
}

impl MigrationImpact {
    fn references(&mut self, table: &Table) {
        self.related_tables
            .extend(table.columns.iter().filter_map(|c| c.target.clone()));
    }

    fn indexes(&mut self, table: &Table, engine: Dialect) {
        if !table.indexes.is_empty()
            || !table.unique.is_empty()
            || !table.conditional_unique.is_empty()
            || table
                .columns
                .iter()
                .any(|c| c.unique || (engine == Dialect::MySql && c.target.is_some()))
        {
            self.risks.insert(MigrationRisk::IndexChange);
        }
    }

    // SQLite modules have the checked CREATE TABLE/INDEX grammar. The
    // server compiler provides physical owners directly via its steps.
    #[cfg(feature = "sqlite")]
    fn sqlite_module(&mut self, ddl: Vec<String>) -> Result<()> {
        for sql in ddl {
            let (name, table) = crate::data::migration::schema::module_object(&sql)?;
            if table {
                self.tables.insert(name.into());
            } else {
                self.risks.insert(MigrationRisk::IndexChange);
                if let Some((_, owner)) = sql.split_once(" ON ")
                    && let Some(owner) = owner.split([' ', '(']).next()
                {
                    let name = owner.trim_matches('"');
                    if !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    {
                        self.tables.insert(name.into());
                    }
                }
            }
        }
        Ok(())
    }
}

impl Migration {
    pub(super) fn impact(&self, engine: Dialect, stage: RolloutStage) -> Result<MigrationImpact> {
        use MigrationRisk::*;
        let mut out = MigrationImpact::default();
        out.coordination.insert(match stage {
            RolloutStage::Expand => "Use one compatible worker version. Check the full expansion window before restarting old HTTP processes.",
            RolloutStage::Contract => "Retire old readers, writers and workers before applying this change.",
            RolloutStage::Data => "Pause writers and workers. Verify transformed rows before continuing.",
            RolloutStage::Coordinate => "Coordinate application and worker cutover. Do not restart old processes against the new schema.",
        });
        if !self.reversible {
            out.coordination.insert(
                "No automatic reverse. Rehearse backup restoration and reconcile later writes.",
            );
        }
        #[cfg(feature = "sqlite")]
        if engine == Dialect::Sqlite {
            out.engine_steps = self.step_count().try_into().map_err(|_| Error::Internal)?;
            out.risks.insert(SqliteWriter);
            out.coordination
                .insert("Reserve the single SQLite writer for the migration transaction.");
        }
        for op in &self.operations {
            #[cfg(feature = "sqlite")]
            if engine == Dialect::Sqlite
                && let Some(table) = self.sqlite_copy_target(op)
            {
                out.rebuilt_tables.insert(table.name.clone());
                out.references(table);
                out.indexes(table, engine);
            }
            match op {
                Change::Data { models, .. } => {
                    out.risks.insert(DataProgram);
                    for model in models {
                        out.tables.insert(
                            self.before
                                .models
                                .get(model)
                                .ok_or(Error::Internal)?
                                .name
                                .clone(),
                        );
                    }
                }
                Change::AddModule { .. } | Change::UpgradeModule { .. } => {
                    #[cfg(feature = "sqlite")]
                    if engine == Dialect::Sqlite {
                        out.sqlite_module(self.after.sqlite_steps(std::slice::from_ref(op))?)?;
                    }
                    out.coordination
                        .insert("Review module SQL and compatibility with workers.");
                }
                Change::CreateTable { model } => {
                    let table = &self.after.models[model];
                    out.tables.insert(table.name.clone());
                    out.references(table);
                    out.indexes(table, engine);
                }
                Change::DropTable { model } => {
                    let table = &self.before.models[model];
                    out.tables.insert(table.name.clone());
                    out.references(table);
                    out.risks.insert(DestructiveChange);
                }
                Change::ColumnMetadata { model, column } => {
                    let after = &self.after.models[model];
                    out.tables.insert(after.name.clone());
                    if engine == Dialect::Postgres
                        && self.before.models[model].column(column)?.db_tablespace
                            != after.column(column)?.db_tablespace
                    {
                        out.risks.insert(IndexChange);
                    }
                }
                Change::DropColumn { model, column } | Change::AddColumn { model, column } => {
                    let table = if matches!(op, Change::DropColumn { .. }) {
                        out.risks.insert(DestructiveChange);
                        &self.before.models[model]
                    } else {
                        &self.after.models[model]
                    };
                    out.tables.insert(table.name.clone());
                    let field = table.column(column)?;
                    if field.generated.is_some() && matches!(op, Change::AddColumn { .. }) {
                        out.risks.insert(ExistingRowUpdate);
                        out.risks.insert(ConstraintValidation);
                        if engine == Dialect::Postgres {
                            out.risks.insert(PostgresPossibleTableRewrite);
                        }
                        out.coordination.insert("Check arithmetic bounds on existing rows before adding a stored generated column.");
                    }
                    out.related_tables.extend(field.target.clone());
                    if field.unique || (engine == Dialect::MySql && field.target.is_some()) {
                        out.risks.insert(IndexChange);
                    }
                }
                Change::AlterKeys { model, add, .. } => {
                    out.tables.insert(self.after.models[model].name.clone());
                    out.risks.insert(IndexChange);
                    if add.iter().any(|key| key.unique) {
                        out.risks.insert(ConstraintValidation);
                    }
                }
                Change::AlterChecks { model, add, .. } => {
                    out.tables.insert(self.after.models[model].name.clone());
                    if !add.is_empty() {
                        out.risks.insert(ConstraintValidation);
                    }
                }
                Change::RenameModel { from, to } => {
                    let old = &self.before.models[from];
                    let new = &self.after.models[to];
                    out.tables.extend([old.name.clone(), new.name.clone()]);
                    if old.name != new.name {
                        out.references(old);
                        out.indexes(new, engine);
                        for table in self.before.models.values() {
                            if table
                                .columns
                                .iter()
                                .any(|c| c.target.as_ref() == Some(&old.name))
                            {
                                out.related_tables.insert(table.name.clone());
                            }
                        }
                    }
                    if from != to {
                        out.coordination
                            .insert("Review model grants and callers that store the old label.");
                    }
                }
                Change::Transform { model, edits } => {
                    let table = &self.after.models[model];
                    out.tables.insert(table.name.clone());
                    for edit in edits {
                        match edit {
                            Edit::ForeignKey { column } | Edit::AccountUuid { column } => {
                                out.related_tables.extend(
                                    self.before.models[model].column(column)?.target.clone(),
                                );
                                if let Some(target) = &table.column(column)?.target {
                                    out.related_tables.insert(target.clone());
                                    out.risks.insert(ConstraintValidation);
                                }
                            }
                            Edit::Rename { to, .. } => {
                                let field = table.column(to)?;
                                out.related_tables.extend(field.target.clone());
                                if field.unique
                                    || table
                                        .unique
                                        .iter()
                                        .chain(&table.indexes)
                                        .any(|key| key.contains(to))
                                {
                                    out.risks.insert(IndexChange);
                                }
                            }
                            Edit::LiteralDefault { .. } | Edit::BoolDefault { .. } => {}
                            Edit::Nullability { field } if table.column(field)?.nullable => {}
                            _ => {
                                out.risks.insert(ConstraintValidation);
                            }
                        }
                    }
                }
            }
        }
        for owner in self.owner_moves(engine) {
            if owner.update.is_some() {
                out.tables.insert(owner.table.into());
                out.risks.insert(ExistingRowUpdate);
            } else {
                out.related_tables.insert(owner.table.into());
            }
        }
        if !out.rebuilt_tables.is_empty() {
            out.coordination
                .insert("Reserve space for the SQLite table copies and recreated indexes.");
        }
        if !out.related_tables.is_empty() {
            out.coordination
                .insert("Review dependent tables and verify references before cutover.");
        }
        Ok(out)
    }
}

impl MigrationImpact {
    pub(super) fn advise(&mut self) {
        use MigrationRisk::*;
        if self.risks.contains(&IndexChange) {
            self.coordination
                .insert("Review index builds or removals, disk space and write availability.");
        }
        if self.risks.contains(&ExistingRowUpdate) {
            self.coordination
                .insert("Check the row update against representative data and verify the result.");
        }
        if self.risks.contains(&MySqlDdlCommit) {
            self.coordination.insert(
                "Check metadata lock waits and rehearse recovery across committed DDL steps.",
            );
        }
        if self.risks.contains(&PostgresTableLock)
            || self.risks.contains(&PostgresIndexBlocksWrites)
        {
            self.coordination
                .insert("Review blocking sessions and set a lock wait budget before applying.");
        }
    }
}
