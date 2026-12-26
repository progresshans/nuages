//! Offline inspection uses the same alignment, replay and diff as apply.
use super::{Change, Error, History, Migrations, Result};

impl Migrations {
    /// Verify the local history chain and check that its final storage schema
    /// matches the registered declarations. Never writes a file or opens a DB.
    /// This does not verify installed migrations or the live schema.
    pub fn check_history(&self) -> Result<()> {
        self.ready().map(drop)
    }
}

pub(super) fn unrecorded(history: &History, steps: &[Change]) -> Error {
    let base = match history.entries.last() {
        Some((entry, _)) => format!("after {:06}.json", entry.id),
        None => "with no migration files".into(),
    };
    // Name the affected objects without printing module SQL or default values.
    let changes = steps
        .iter()
        .map(|step| match step {
            Change::AddModule { name } => format!("module {name}"),
            Change::UpgradeModule { name, from, to } => format!("module {name} v{from} to v{to}"),
            Change::CreateTable { model } => format!("model {model}"),
            Change::AddColumn { model, column } => format!("column {model}.{column}"),
            Change::AlterKeys { model, .. } => format!("keys on {model}"),
            Change::AlterChecks { model, .. } => format!("checks on {model}"),
            Change::Transform { model, .. } => format!("transformation of {model}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    Error::Schema(format!(
        "unrecorded storage changes {base}: {changes}. Review the declarations and run migrations make"
    ))
}
