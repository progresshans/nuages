//! SQLite and the server engines validate their own journals and live
//! catalogs. Render the verified positions and recovery direction once.
use super::{MigrationId, graph::Event};
use serde::Serialize;
use std::fmt;

/// The installation observed by [crate::Project::migration_status]. The
/// pending suffix describes this plan only. Select app work by name.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct MigrationStatus {
    pub entries: Vec<MigrationRecord>,
    /// Number of original files covered by a compact first journal row.
    pub squashed_through: Option<usize>,
    /// App migrations contained in that row, in reviewed installation order.
    pub squashed_apps: Vec<MigrationId>,
    /// Account identity transitions have their own checkpoint after DDL.
    pub identity: Option<&'static str>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct MigrationRecord {
    /// Logical position in this installation. A squash can skip early IDs.
    pub id: usize,
    pub checksum: String,
    pub app: Option<MigrationId>,
    /// The original position reversed by this journal event.
    pub undo_of: Option<usize>,
    pub state: MigrationState,
    pub recovery: Option<MigrationRecovery>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum MigrationState {
    Applied,
    Unapplied,
    Pending,
    Applying,
    Unapplying,
    Reverting,
}

/// A MySQL DDL transition with a durable intent and a verified checkpoint.
/// The suggested commands finish this step, not the original request's
/// remaining work. Review the original target again after recovery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct MigrationRecovery {
    pub recorded: usize,
    pub observed: usize,
    pub steps: usize,
    pub plan: String,
    pub resume: String,
}

impl MigrationStatus {
    pub(super) fn checked(
        rows: impl Iterator<Item = (usize, String, Option<Event>)>,
        applied: usize,
        mut interrupted: Option<(MigrationState, MigrationRecovery)>,
        squashed_apps: Vec<MigrationId>,
    ) -> Self {
        let mut rows = rows.peekable();
        let squashed_through = rows.peek().map(|row| row.0).filter(|&id| id > 1);
        let last = applied + squashed_through.unwrap_or(1) - 1;
        let entries = rows
            .enumerate()
            .map(|(index, (id, checksum, event))| {
                let undo_of = event.as_ref().and_then(|e| e.undo_of);
                let (state, recovery) = if index < applied {
                    let state = if event.as_ref().is_some_and(|e| e.is_unapplied(last)) {
                        MigrationState::Unapplied
                    } else {
                        MigrationState::Applied
                    };
                    (state, None)
                } else if index == applied
                    && let Some((state, recovery)) = interrupted.take()
                {
                    (state, Some(recovery))
                } else {
                    (MigrationState::Pending, None)
                };
                MigrationRecord {
                    id,
                    checksum,
                    app: event.map(|e| e.id),
                    undo_of,
                    state,
                    recovery,
                }
            })
            .collect();
        Self {
            entries,
            squashed_through,
            squashed_apps,
            identity: None,
        }
    }
}

impl fmt::Display for MigrationStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(id) = self.squashed_through {
            f.write_str(&super::squash::notice(id))?;
            if !self.squashed_apps.is_empty() {
                write!(f, "-- Covered app migrations")?;
                for app in &self.squashed_apps {
                    write!(f, " {app}")?;
                }
                writeln!(f)?;
            }
        }
        for entry in &self.entries {
            let state = match entry.state {
                MigrationState::Applied => "applied",
                MigrationState::Unapplied => "unapplied",
                MigrationState::Pending => "pending",
                MigrationState::Applying => "applying",
                MigrationState::Unapplying => "unapplying",
                MigrationState::Reverting => "reverting",
            };
            write!(f, "{:06} {state}", entry.id)?;
            if let Some(r) = &entry.recovery {
                write!(
                    f,
                    " (recorded={}, observed={}/{}, run {} to resume)",
                    r.recorded, r.observed, r.steps, r.resume
                )?;
            }
            write!(f, " {}", entry.checksum)?;
            if let Some(id) = &entry.app {
                match entry.undo_of {
                    Some(original) => write!(f, " unapply {id} from {original:06}")?,
                    None => write!(f, " {id}")?,
                }
            }
            writeln!(f)?;
        }
        if let Some(identity) = self.identity {
            writeln!(f, "\n{identity}")?;
        }
        Ok(())
    }
}
