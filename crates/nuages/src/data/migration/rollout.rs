//! Review a transition from a known history prefix. Older binaries can
//! opt in only to checked, nullable scalar additions, at one pinned tip.
use super::{
    Change, Error, History, Migration, MigrationId, MigrationPoint, MigrationPreview, Migrations,
    Result,
};
use crate::db::Dialect;
use serde::Serialize;

mod impact;
#[cfg(test)]
mod tests;
pub use impact::{MigrationImpact, MigrationRisk};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RolloutStage {
    /// Only optional scalar columns without constraints on existing columns.
    Expand,
    /// Run a registered data migration and confirm the results before cutover.
    Data,
    /// Retire earlier readers and writers first.
    Contract,
    /// Review locks, key semantics or module behavior with the operator.
    Coordinate,
}

#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct RolloutStep {
    /// App identity when the step is part of a graph. Preview positions
    /// belong to this report and can differ from the installed journal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_migration: Option<MigrationId>,
    pub stage: RolloutStage,
    pub checksum: String,
    pub migration: MigrationPreview,
    /// Present only for [crate::Project::rollout_impact].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impact: Option<MigrationImpact>,
}

/// Offline comparison of the current app with a checked local history.
/// Compare the prefix against the actual database's migration status.
/// This does not predict engine lock durations or inspect application code.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct Rollout {
    /// Logical length including the numbered prefix.
    pub from: usize,
    /// The caller's app frontier. Empty for numeric sources.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub from_apps: Vec<MigrationId>,
    pub from_checksum: Option<String>,
    pub through: usize,
    /// For a graph, this binds the source boundary and every file.
    /// For a numbered history, this is the final file checksum as before.
    pub through_checksum: Option<String>,
    pub allows_old_http: bool,
    pub steps: Vec<RolloutStep>,
    /// The configured compiler used for the optional impact report.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<&'static str>,
}

impl Migration {
    pub(super) fn rollout_stage(&self) -> Result<RolloutStage> {
        use RolloutStage::*;
        let mut phase = None;
        for change in &self.operations {
            let next = match change {
                Change::AddColumn { model, column } => {
                    let field = self
                        .after
                        .models
                        .get(model)
                        .ok_or(Error::Internal)?
                        .column(column)?;
                    if field.nullable
                        && field.default.is_none()
                        && field.literal_default.is_none()
                        && field.generated.is_none()
                        && field.target.is_none()
                        && !field.unique
                        && !field.kind.is_key()
                        && !field.kind.is_ref()
                        && field.kind != crate::data::Kind::Revision
                    {
                        Expand
                    } else {
                        Coordinate
                    }
                }
                Change::Data { .. } => Data,
                Change::DropTable { .. }
                | Change::DropColumn { .. }
                | Change::RenameModel { .. } => Contract,
                Change::Transform { edits, .. }
                    if edits
                        .iter()
                        .any(|e| matches!(e, super::upgrade::Edit::Rename { .. })) =>
                {
                    Contract
                }
                _ => Coordinate,
            };
            phase = Some(match (phase, next) {
                (Some(Contract), _) | (_, Contract) => Contract,
                (Some(prior), _) if prior != next => Coordinate,
                _ => next,
            });
        }
        Ok(phase.unwrap_or(Coordinate))
    }
}

impl Migrations {
    /// Plan the recorded migrations after a numbered prefix, one app
    /// migration or an array of app migrations with all their dependencies.
    /// Zero describes a new installation and cannot authorize an old process.
    pub fn rollout_from(&self, from: impl Into<MigrationPoint>) -> Result<Rollout> {
        self.rollout_for(from.into(), None)
    }

    pub(crate) fn rollout_for(
        &self,
        point: MigrationPoint,
        dialect: Option<Dialect>,
    ) -> Result<Rollout> {
        let (history, from) = self.ready_at(&point)?;
        if let Some(dialect) = dialect {
            for (entry, _) in &history.entries {
                entry.after.require_engine(dialect)?;
            }
        }
        let through = history.entries.len();
        let mut plan = Rollout {
            from,
            from_apps: match point {
                MigrationPoint::Number(_) => Vec::new(),
                MigrationPoint::Apps(frontier) => frontier,
            },
            through,
            from_checksum: history.window_checksum(0, from),
            through_checksum: history.window_checksum(from, through),
            allows_old_http: from > 0 && from < through,
            steps: Vec::new(),
            engine: dialect.map(Dialect::name),
        };
        for (entry, checksum) in history.entries.iter().skip(from) {
            let stage = entry.rollout_stage()?;
            plan.allows_old_http &= stage == RolloutStage::Expand;
            plan.steps.push(RolloutStep {
                app_migration: history.app_id(entry.id).cloned(),
                stage,
                checksum: checksum.clone(),
                migration: entry.as_preview()?,
                impact: dialect
                    .map(|engine| entry.impact(engine, stage))
                    .transpose()?,
            });
        }
        // Compile the entire prefix too. A removed key or old physical name
        // can determine the DDL and recovery markers of a later migration.
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        if let Some(engine @ (Dialect::Postgres | Dialect::MySql)) = dialect {
            super::server::rollout_impact(history, engine, &mut plan)?;
        }
        for impact in plan
            .steps
            .iter_mut()
            .filter_map(|step| step.impact.as_mut())
        {
            impact.advise();
        }
        Ok(plan)
    }

    // Only Project's startup check receives this copy. Never change the
    // migration handle used for apply/revert, normal startup or diagnostics.
    pub(crate) fn expanded(&self, from: MigrationPoint, checksum: &str) -> Result<Self> {
        if matches!(from, MigrationPoint::Number(0))
            || checksum.len() != 64
            || !checksum.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::Invalid(
                "expected a nonempty source and full expansion checksum",
            ));
        }
        let mut copy = self.clone();
        copy.expansion = Some((from, checksum.to_owned()));
        Ok(copy)
    }

    pub(super) fn expanded_history(
        &self,
        point: &MigrationPoint,
        checksum: &str,
    ) -> Result<History> {
        let (history, from) = self.history_at(point, true)?;
        if from == 0
            || from >= history.entries.len()
            || history
                .window_checksum(from, history.entries.len())
                .as_deref()
                != Some(checksum)
        {
            return Err(Error::Schema(
                "migration window or expansion checksum does not match local history".into(),
            ));
        }
        let before = &history.entries[from - 1].0.after;
        let mut source = self.schema()?;
        source.align(before);
        if &source != before {
            return Err(Error::Schema(
                "old declarations do not match the requested source migration".into(),
            ));
        }
        for (step, _) in &history.entries[from..] {
            if step.rollout_stage()? != RolloutStage::Expand {
                return Err(Error::Schema(format!(
                    "migration {} requires coordinated deployment. Stop old writers and use the current app",
                    step.id
                )));
            }
        }
        // The engine still verifies the ledger and the full physical schema.
        Ok(history)
    }
}
