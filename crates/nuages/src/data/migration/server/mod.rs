//! Server history binds both the portable file and the exact target plan.
//! Catalog fingerprints cover definitions only, never row data or the current
//! value of an identity / AUTO_INCREMENT counter.
#[cfg(feature = "mysql")]
mod mysql;
#[cfg(feature = "mysql")]
mod mysql_keys;
mod plan;
#[cfg(feature = "postgres")]
mod postgres;

#[cfg(test)]
pub(super) mod tests;
#[cfg(test)]
mod uuid_tests;

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

use super::{HISTORY, MigrationRecovery, MigrationState, Migrations};
use crate::{Error, Result, db::Dialect};
#[cfg(feature = "mysql")]
use plan::Step;
use plan::{Batch, Plan, Target};

const HISTORY_COLUMNS: &str = "CREATE TABLE nuages_migrations (
    id BIGINT PRIMARY KEY,
    checksum VARCHAR(64) NOT NULL,
    ddl_checksum VARCHAR(64) NOT NULL,
    status VARCHAR(16) NOT NULL,
    completed_steps BIGINT NOT NULL,
    catalog_checksum VARCHAR(64) NOT NULL,
    applied_at BIGINT
)";
const READ_HISTORY: &str =
    "SELECT id, checksum, ddl_checksum, status, completed_steps, catalog_checksum
    FROM nuages_migrations ORDER BY id";

type Record = (i64, String, String, String, i64, String);

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[derive(Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Fact {
    table: String,
    kind: &'static str,
    name: String,
    stamp: String,
    detail: String,
}

#[derive(Default)]
struct Catalog(BTreeSet<Fact>);

impl Catalog {
    fn has_history(&self) -> bool {
        self.0
            .iter()
            .any(|f| f.table == HISTORY && f.kind == "table")
    }

    // A live reference is trusted only after the normal inspector has
    // verified its complete initial journal and catalog. No caller-provided
    // digest can substitute for this comparison.
    fn matches_reference(&self, plan: &Plan, reference: &Catalog, journal: bool) -> Result<()> {
        for name in &plan.tables {
            if !reference
                .0
                .iter()
                .any(|f| f.kind == "table" && &f.table == name)
            {
                return Err(Error::Schema(format!(
                    "baseline reference is missing {name}"
                )));
            }
        }
        let mut differing = self
            .0
            .symmetric_difference(&reference.0)
            .filter(|f| journal || f.table != HISTORY);
        if let Some(fact) = differing.next() {
            return Err(Error::Schema(format!(
                "baseline mismatch on {} ({} definition). Compare the live catalog to the reference install",
                fact.table, fact.kind
            )));
        }
        if self.has_history() != journal {
            return Err(Error::Schema("unexpected baseline journal".into()));
        }
        Ok(())
    }

    fn hash(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(&self.0)?))
    }
}

#[derive(Default)]
struct State {
    installed: bool,
    applied: usize,
    running: bool,
    reversing: bool,
    recorded: usize,
    observed: usize,
}

fn mismatch(id: i64, reason: &str) -> Error {
    Error::Schema(format!(
        "migration {id}: {reason}. Inspect the database and restore the recorded definition before retrying"
    ))
}

fn ddl_error(id: i64, index: usize, err: sqlx::Error) -> Error {
    match err {
        sqlx::Error::Database(db) => Error::Schema(format!(
            "migration {id}, step {} failed (database code {})",
            index + 1,
            db.code().as_deref().unwrap_or("unknown")
        )),
        other => other.into(),
    }
}

impl Plan {
    fn history_ddl(&self) -> String {
        if self.dialect == Dialect::MySql {
            format!(
                "{HISTORY_COLUMNS} ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin COMMENT 'nuages:history:1'"
            )
        } else {
            HISTORY_COLUMNS.into()
        }
    }

    fn state(
        &self,
        records: &[Record],
        catalog: &Catalog,
        _object_checkpoint: Option<(String, bool)>,
    ) -> Result<State> {
        let mut state = State {
            installed: catalog.has_history(),
            ..Default::default()
        };
        if records.is_empty() {
            if catalog.0.iter().any(|f| f.table != HISTORY)
                || (state.installed && self.dialect != Dialect::MySql)
            {
                return Err(mismatch(
                    1,
                    "managed objects exist without matching history",
                ));
            }
            // MySQL may have stopped just after creating the history table.
            return Ok(state);
        }
        for (i, (id, checksum, ddl, status, steps, _)) in records.iter().enumerate() {
            let batch = self
                .batches
                .get(i)
                .ok_or_else(|| mismatch(*id, "missing file"))?;
            if batch.id != *id {
                return Err(mismatch(*id, "unexpected migration order"));
            }
            if batch.checksum != *checksum {
                return Err(super::checksum_conflict(
                    *id,
                    "file",
                    checksum,
                    &batch.checksum,
                ));
            }
            if batch.ddl_checksum != *ddl {
                return Err(super::checksum_conflict(
                    *id,
                    "generated SQL",
                    ddl,
                    &batch.ddl_checksum,
                ));
            }
            let count = usize::try_from(*steps).map_err(|_| mismatch(*id, "invalid step count"))?;
            match status.as_str() {
                "applied" if count == batch.step_count() => state.applied += 1,
                "applying" | "reverting"
                    if self.dialect == Dialect::MySql
                        && i + 1 == records.len()
                        && count < batch.steps(status == "reverting").len() =>
                {
                    state.running = true;
                    state.reversing = status == "reverting";
                    state.recorded = count;
                    state.observed = count;
                }
                _ => return Err(mismatch(*id, "invalid migration state or step count")),
            }
        }
        let Some((id, _, _, _, _, recorded_hash)) = records.last() else {
            return Err(Error::Internal);
        };
        #[cfg(feature = "mysql")]
        if state.running {
            let step = &self.batches[state.applied].steps(state.reversing)[state.recorded];
            if step.object_checkpoint() {
                let (proof, changed) = _object_checkpoint.ok_or(Error::Internal)?;
                if proof != *recorded_hash {
                    return Err(mismatch(
                        *id,
                        "unexpected changes during table rename or removal",
                    ));
                }
                if !changed && matches!(step.target, Target::DropColumn(_) | Target::DropTable) {
                    let previous = records.iter().rev().nth(1).ok_or(Error::Internal)?;
                    if previous.5 != catalog.hash()? {
                        return Err(mismatch(*id, "definition changed before removal"));
                    }
                }
                state.observed += usize::from(changed);
                return Ok(state);
            }
            if let Target::Keys(keys) = &step.target {
                let (proof, changed) = keys.checkpoint(&step.table, catalog)?;
                if proof != *recorded_hash {
                    return Err(mismatch(
                        *id,
                        "unexpected changes outside the constraint or index operation",
                    ));
                }
                state.observed += usize::from(changed);
                return Ok(state);
            }
        }
        if catalog.hash()? != *recorded_hash {
            // A MySQL DDL statement and the following journal update cannot
            // share a transaction. Only one unrecorded step can be present.
            #[cfg(feature = "mysql")]
            if state.running {
                let batch = &self.batches[state.applied];
                let step = &batch.steps(state.reversing)[state.recorded];
                if step.completed(catalog, recorded_hash, &batch.created)? {
                    state.observed += 1;
                    return Ok(state);
                }
            }
            return Err(mismatch(*id, "schema drift or incomplete DDL"));
        }
        Ok(state)
    }

    // Aborting the wrong request and rendering status must point at the
    // same resumable operation. A forward retry targets only this batch.
    fn interruption(&self, state: &State) -> (MigrationState, MigrationRecovery) {
        let batch = &self.batches[state.applied];
        let (phase, plan, resume) = if state.reversing {
            (
                MigrationState::Reverting,
                "plan --reverse".to_owned(),
                "revert".to_owned(),
            )
        } else if let Some(event) = &batch.app
            && event.undo_of.is_some()
        {
            (
                MigrationState::Unapplying,
                format!("plan --unapply {}", event.id),
                format!("revert --unapply {}", event.id),
            )
        } else {
            // For a compact first batch any covered app requests the whole
            // checkpoint. Its journal position is never a numbered target.
            let target = batch
                .app
                .as_ref()
                .map(|e| &e.id)
                .or_else(|| self.squashed_apps.last())
                .map_or_else(|| batch.id.to_string(), ToString::to_string);
            (
                MigrationState::Applying,
                format!("plan --target {target}"),
                format!("apply --target {target}"),
            )
        };
        (
            phase,
            MigrationRecovery {
                recorded: state.recorded,
                observed: state.observed,
                steps: batch.steps(state.reversing).len(),
                plan: format!("migrations {plan}"),
                resume: format!("migrations {resume}"),
            },
        )
    }

    fn interrupted(&self, state: &State) -> Error {
        let (_, retry) = self.interruption(state);
        Error::Schema(format!(
            "interrupted migration. Review {} and resume with {}",
            retry.plan, retry.resume
        ))
    }

    fn pending(&self, state: &State, reverse: bool) -> Result<Vec<&Batch>> {
        if state.running
            && (state.reversing != reverse
                || (!state.reversing
                    && self.batches[state.applied]
                        .app
                        .as_ref()
                        .is_some_and(|event| !event.selected)))
        {
            return Err(self.interrupted(state));
        }
        // An interrupted reverse still owns its journal row. The target
        // must include finishing that transition before crossing another.
        let current = state.applied + usize::from(state.reversing);
        let first = self.batches.first().map_or(1, |batch| batch.id as usize);
        let range = super::squash::steps(first, current, self.batches.len(), self.target, reverse)?;
        if state.running && range.is_empty() {
            return Err(self.interrupted(state));
        }
        let mut batches = self.batches[range].iter().collect::<Vec<_>>();
        if reverse {
            batches.reverse();
            for batch in &batches {
                if !batch.reversible() {
                    return Err(Error::Schema(format!(
                        "migration {} is irreversible. Restore a verified backup before rolling back this change",
                        batch.id
                    )));
                }
            }
        }
        Ok(batches)
    }

    // The first physical journal row can stand for multiple logical files.
    fn installed_count(&self, batch: &Batch) -> usize {
        self.batches.partition_point(|step| step.id <= batch.id)
    }

    // Compare logical journal IDs after the installed prefix, inverses
    // and remaining independent app steps have been bound. A squashed
    // first batch can stand for multiple IDs.
    fn reaches_tip(&self) -> bool {
        self.target
            .is_none_or(|stop| stop == self.batches.last().map_or(0, |batch| batch.id as usize))
    }

    fn check(&self, state: &State) -> Result<()> {
        if state.running {
            return Err(self.interrupted(state));
        }
        if state.applied != self.batches.len() {
            return Err(Error::Schema(
                "pending migrations, run migrations plan and apply".into(),
            ));
        }
        Ok(())
    }

    fn status(self, state: &State) -> super::MigrationStatus {
        let interrupted = state.running.then(|| self.interruption(state));
        super::MigrationStatus::checked(
            self.batches
                .into_iter()
                .map(|batch| (batch.id as usize, batch.checksum, batch.app)),
            state.applied,
            interrupted,
            self.squashed_apps,
        )
    }

    fn plan(&self, state: &State, reverse: bool) -> Result<String> {
        let pending = self.pending(state, reverse)?;
        if pending.is_empty() {
            return Ok("No pending migrations.".into());
        }
        let mut text = if self.dialect == Dialect::Postgres {
            String::from(
                "PostgreSQL transaction with advisory lock. DDL may acquire exclusive table locks.\n",
            )
        } else {
            String::from(
                "MySQL session lock. InnoDB DDL commits implicitly and may rebuild or lock a table.\n",
            )
        };
        text.push_str("Back up before applying. Pause writers until verification is complete.\n");
        if let Some(first) = self.batches.first()
            && first.id > 1
        {
            text.push_str(&super::squash::notice(first.id as usize));
        }
        if let Some(target) = self.target {
            text.push_str(&format!("-- Stop at migration {target:06}.\n"));
        } else if reverse {
            text.push_str("-- Revert the last applied migration.\n");
        }
        if !state.installed {
            text.push_str(&format!("{};\n", self.history_ddl()));
        }
        for (i, batch) in pending.iter().enumerate() {
            let mode = if !batch.reversible() {
                "irreversible"
            } else {
                "reversible"
            };
            if let Some(event) = &batch.app {
                text.push_str(&format!("-- App migration {event}\n"));
            }
            text.push_str(&format!("-- {:06} {mode}\n", batch.id));
            for check in batch.checks(reverse) {
                text.push_str(&check.preview());
            }
            let skip = if i == 0 { state.observed } else { 0 };
            if i == 0 && state.running {
                text.push_str(&format!(
                    "-- Resume after {skip} verified step(s), {} recorded.\n",
                    state.recorded
                ));
            }
            for check in &batch.minimum_checks {
                text.push_str(&format!("{};\n", check.sql));
            }
            if let Some((program, _)) = &batch.data {
                text.push_str(&program.preview(reverse));
            } else if batch.join {
                text.push_str("-- Join app migration branches without changing tables.\n");
            } else if batch.steps.is_empty() {
                text.push_str("-- Record the model label without changing the physical table.\n");
            }
            for owner in &batch.owners {
                text.push_str(&format!(
                    "-- Check for existing file owners at {}\n{};\n",
                    owner.to, owner.probe
                ));
            }
            for step in &batch.steps(reverse)[skip..] {
                match &step.target {
                    Target::DropColumn(column) => text.push_str(&format!(
                        "-- Permanently discard {}.{}. Restore from backup to undo.\n",
                        step.table, column.name
                    )),
                    Target::DropTable => text.push_str(&format!(
                        "-- Permanently discard {} and all its rows. Restore from backup to undo.\n",
                        step.table
                    )),
                    _ => {}
                }
                #[cfg(feature = "mysql")]
                if let Target::Keys(keys) = &step.target {
                    text.push_str(if keys.auto_increment {
                        "-- Preserve AUTO_INCREMENT and column comments. Verify indexes and constraints.\n"
                    } else {
                        "-- Preserve UUIDs and column comments. Verify indexes and constraints.\n"
                    });
                }
                if step.added_reference().is_some() {
                    text.push_str("-- Stop if any orphan row is found.\n");
                }
                if self.dialect == Dialect::MySql
                    && let Some(primary) = step.edited_key_kind()
                {
                    text.push_str(if primary == crate::data::Kind::Key {
                        "-- Preserve current AUTO_INCREMENT and stamp the verified catalog at apply time.\n"
                    } else {
                        "-- Keep existing UUIDs and stamp the verified catalog at apply time.\n"
                    });
                }
                if let Some((_, _, value)) = step.backfill(self.dialect) {
                    text.push_str(&format!(
                        "-- Bind {:?} to update and verify existing rows\n",
                        value
                    ));
                }
                for statement in step.statements(self.dialect) {
                    text.push_str(&statement);
                    text.push_str(";\n");
                }
            }
            for owner in &batch.owners {
                if let Some(update) = &owner.update {
                    text.push_str(&format!(
                        "-- Move file ownership from {} to {} with the completion record\n{};\n",
                        owner.from, owner.to, update
                    ));
                }
            }
        }
        Ok(text)
    }
}

/// Use the same checked forward batches as the engine. The local history
/// alone cannot tell whether MySQL will copy a table or how long locks last.
pub(super) fn rollout_impact(
    history: super::History,
    dialect: Dialect,
    rollout: &mut super::Rollout,
) -> Result<()> {
    use super::MigrationRisk::*;
    let plan = Plan::compile(history, dialect)?;
    if plan.batches.len() != rollout.through {
        return Err(Error::Internal);
    }
    for (step, batch) in rollout.steps.iter_mut().zip(&plan.batches[rollout.from..]) {
        if step.migration.id as i64 != batch.id || step.checksum != batch.checksum {
            return Err(Error::Internal);
        }
        let impact = step.impact.as_mut().ok_or(Error::Internal)?;
        impact.engine_steps = batch.step_count();
        if !batch.checks.is_empty() || !batch.minimum_checks.is_empty() {
            impact.risks.insert(ConstraintValidation);
        }
        for ddl in &batch.steps {
            impact.tables.insert(ddl.table.clone());
            if ddl.backfill(dialect).is_some() || ddl.row_copy(dialect).is_some() {
                impact.risks.insert(ExistingRowUpdate);
            }
            // Target::Index also represents checks and foreign keys. Only
            // direct CREATE INDEX statements use the ordinary blocking build.
            let create_index =
                ddl.sql.starts_with("CREATE INDEX ") || ddl.sql.starts_with("CREATE UNIQUE INDEX ");
            if create_index {
                impact.risks.insert(IndexChange);
            }
            if dialect == Dialect::MySql {
                impact.risks.extend([MySqlMetadataLock, MySqlDdlCommit]);
                if ddl.sql.starts_with("ALTER TABLE ") {
                    impact.risks.insert(MySqlPossibleTableCopy);
                }
                if matches!(
                    &ddl.target,
                    Target::Foreign { .. } | Target::ForeignIndex { .. }
                ) {
                    impact.risks.insert(IndexChange);
                }
            } else if create_index {
                impact.risks.insert(PostgresIndexBlocksWrites);
            } else if !matches!(&ddl.target, Target::Table(_)) {
                impact.risks.insert(PostgresTableLock);
                if matches!(&ddl.target, Target::Account(_)) {
                    impact.risks.insert(PostgresPossibleTableRewrite);
                }
            }
        }
    }
    Ok(())
}
