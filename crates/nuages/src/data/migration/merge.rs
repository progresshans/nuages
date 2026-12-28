//! Append independent changes on top of the local chain. The incoming
//! branch provides evidence of intent. The registered app supplies the DDL.
mod ordered;
mod review;
pub use review::{BranchPoint, BranchStep, MergeReview};
mod reversible;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use super::{Change, History, Migration, Migrations, Schema, Table};
use crate::{Error, Result};

#[cfg(test)]
pub(super) mod tests;

struct Merge {
    preview: String,
    file: Option<Migration>,
}

impl Migrations {
    /// Check both migration directories and show the common ancestor, branch
    /// tips and proposed operation order. This never writes a file or opens a DB.
    pub fn preview_merge(&self, source: impl AsRef<Path>) -> Result<String> {
        Ok(self.merge_plan(source.as_ref())?.preview)
    }

    /// Append missing additions or one independent, reversible batch of key
    /// or CHECK changes. Register the combined models first. Existing files
    /// on both branches are preserved. Returns `None` when everything is present.
    ///
    /// Supply the directory containing migration files. Keep the history
    /// already applied to the target database on the local side.
    /// A reversible merge can be reverted to that local state. Changes to
    /// the same columns require manual ordering unless already identical.
    /// Preserve intermediate replacements, transformations and new module
    /// dependencies separately instead of combining them into one file.
    pub fn merge_from(&self, source: impl AsRef<Path>) -> Result<Option<PathBuf>> {
        self.merge_plan(source.as_ref())?
            .file
            .map(|file| self.append(&file))
            .transpose()
    }

    fn branches(&self, source: &Path) -> Result<(History, History, usize, String)> {
        let (local, incoming, common, preview) = self.branch_pair(source)?;
        validate_suffix(&local, common, "Local")?;
        validate_suffix(&incoming, common, "Incoming")?;
        Ok((local, incoming, common, preview))
    }

    fn branch_pair(&self, source: &Path) -> Result<(History, History, usize, String)> {
        if !source.is_dir() {
            return Err(Error::Schema(
                "supply the incoming migrations directory".into(),
            ));
        }
        let local = self.history()?;
        let mut incoming = Self::new(source);
        incoming.programs.clone_from(&self.programs);
        let incoming = incoming.history()?;
        local.numbered_only()?;
        incoming.numbered_only()?;
        let common = local
            .entries
            .iter()
            .zip(&incoming.entries)
            .take_while(|(a, b)| a.1 == b.1)
            .count();
        if common == 0 {
            return Err(Error::Schema(
                "migration branches need a shared file checksum".into(),
            ));
        }
        let checksum = &local.entries[common - 1].1;
        let mut preview = format!("Common {common:06} {checksum}\n");
        for (side, branch) in [("Local", &local), ("Incoming", &incoming)] {
            let tip = branch.previous().ok_or(Error::Internal)?;
            preview.push_str(&format!("{side} {:06} {}\n", tip.id, tip.checksum));
        }

        Ok((local, incoming, common, preview))
    }

    fn merge_plan(&self, source: &Path) -> Result<Merge> {
        let (local, incoming, common, mut preview) = self.branches(source)?;
        let base = &local.entries[common - 1].0;
        let mut union = local.latest.clone();
        let retained = &local.entries[common..];
        let proposed = &incoming.entries[common..];
        let version = match proposed {
            [(entry, _)] if entry.reversible => {
                reversible::combine(retained, entry, &mut union)?;
                Some(entry.version)
            }
            [] => None,
            _ => {
                reversible::require_additions(proposed, "Incoming")?;
                reversible::require_additions(retained, "Local")?;
                combine(&base.after, &mut union, &incoming.latest)?;
                None
            }
        };
        let mut after = self.schema()?;
        after.align(&union);
        if after != union {
            require_registered(&union, &after, "missing from the app")?;
            require_registered(&after, &union, "not in either history")?;
            return Err(Error::Schema("combined schema differs from the app".into()));
        }
        let operations = after.changes_from(&local.latest)?;
        if operations.is_empty() {
            preview.push_str("No missing changes.\n");
            return Ok(Merge {
                preview,
                file: None,
            });
        }

        if operations
            .iter()
            .any(|op| op.reversible_version() != version)
        {
            return Err(Error::Schema(
                "record each type of migration in a separate file".into(),
            ));
        }
        ensure_module_order(proposed, &operations)?;
        let id = local.entries.len() + 1;
        let file = Migration {
            version: version.unwrap_or(2),
            id,
            parent: local.previous(),
            before: local.latest,
            after,
            operations,
            statements: vec![],
            #[cfg(feature = "sqlite")]
            script: vec![],
            reversible: version.is_some(),
            program: None,
        };
        file.check_key_declarations()?;
        preview.push_str(&format!("Append {id:06}.json\n"));
        if file.reversible {
            reversible::preview(&file, &mut preview)?;
        } else {
            for op in &file.operations {
                let action = match op {
                    Change::AddModule { name } => format!("Add module {name}"),
                    Change::CreateTable { model } => format!("Create table for {model}"),
                    Change::AddColumn { model, column } => format!("Add column {model}.{column}"),
                    _ => return Err(Error::Internal),
                };
                preview.push_str(&format!("  {action}\n"));
            }
        }
        Ok(Merge {
            preview,
            file: Some(file),
        })
    }
}

// A v2 file runs modules in name order before model DDL. Do not move a
// module ahead of a table, column or other module it may depend on. The
// local prefix is already installed. No parsing of trusted module SQL is
// necessary to decide whether collapsing this suffix preserves that order.
fn ensure_module_order(incoming: &[(Migration, String)], pending: &[Change]) -> Result<()> {
    if !pending
        .iter()
        .any(|op| matches!(op, Change::AddModule { .. }))
    {
        return Ok(());
    }
    let mut previous = None;
    let mut model_change = false;
    for op in incoming.iter().flat_map(|(m, _)| &m.operations) {
        if !pending.contains(op) {
            continue;
        }
        if let Change::AddModule { name } = op {
            if model_change || previous.is_some_and(|last: &str| last > name.as_str()) {
                return Err(conflict(
                    name,
                    "merging into one file would reorder module dependencies. Keep these changes in separate migrations",
                ));
            }
            previous = Some(name.as_str());
        } else {
            model_change = true;
        }
    }
    Ok(())
}

// A final schema alone cannot reproduce data edits, intermediate constraints
// or their ordering. Inspect the entire suffix, including changes later undone.
fn validate_suffix(branch: &History, common: usize, side: &str) -> Result<()> {
    for (entry, _) in &branch.entries[common..] {
        if let Some(name) = entry.operations.iter().find_map(|op| match op {
            Change::UpgradeModule { name, .. } => Some(name),
            _ => None,
        }) {
            return Err(conflict(
                name,
                "keep the module upgrade in its own history before merging later changes",
            ));
        }
        if matches!(entry.version, 3 | 6 | 7 | 8) {
            let location = entry
                .operations
                .iter()
                .find_map(|change| match change {
                    Change::Data { name, version, .. } => Some(format!(" for {name} v{version}")),
                    Change::DropTable { model } => Some(format!(" removing {model}")),
                    Change::DropColumn { model, column } => {
                        Some(format!(" removing {model}.{column}"))
                    }
                    Change::RenameModel { from, to } => Some(format!(" from {from} to {to}")),
                    Change::Transform { model, edits } => edits
                        .first()
                        .map(|edit| format!(" at {model}.{}", edit.destination())),
                    _ => None,
                })
                .unwrap_or_default();
            return Err(Error::Schema(format!(
                "{side} migration {:06}{location} requires manual ordering. Keep the applied files and replay each transformation separately before merging later changes",
                entry.id
            )));
        }
        if entry.reversible {
            entry.check_key_declarations()?;
        }
    }
    // Identical additions on two branches can be coalesced. A duplicate
    // inside one branch would produce invalid DDL and must not disappear.
    for (model, table) in &branch.latest.models {
        let mut seen = BTreeSet::new();
        for column in &table.columns {
            if !seen.insert(column.name.to_ascii_lowercase()) {
                return Err(conflict(
                    &format!("{model}.{}", column.name),
                    "duplicate column",
                ));
            }
        }
    }
    Ok(())
}

fn conflict(object: &str, reason: &str) -> Error {
    Error::Schema(format!("migration merge conflict at {object}: {reason}"))
}

fn combine(base: &Schema, local: &mut Schema, source: &Schema) -> Result<()> {
    for (name, sql) in &source.modules {
        if local.modules.get(name).is_some_and(|s| s != sql) {
            return Err(conflict(name, "different module definitions"));
        }
        local
            .modules
            .entry(name.clone())
            .or_insert_with(|| sql.clone());
    }
    for (model, incoming) in &source.models {
        let Some(table) = local.models.get_mut(model) else {
            if let Some((other, _)) = local
                .models
                .iter()
                .find(|(_, t)| t.name.eq_ignore_ascii_case(&incoming.name))
            {
                return Err(conflict(
                    model,
                    &format!("table {} already belongs to {other}", incoming.name),
                ));
            }
            local.models.insert(model.clone(), incoming.clone());
            continue;
        };
        // Only an existing common model can safely receive independent fields.
        // A model created twice must have the same storage definition.
        if !base.models.contains_key(model) {
            require_table(model, incoming, table, "different new model definitions")?;
            require_table(model, table, incoming, "different new model definitions")?;
            continue;
        }
        for column in &incoming.columns {
            let existing = table
                .columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(&column.name));
            match existing {
                Some(c) if c != column => {
                    return Err(conflict(
                        &format!("{model}.{}", column.name),
                        "different column definitions",
                    ));
                }
                Some(_) => {}
                None => table.columns.push(column.clone()),
            }
        }
    }
    Ok(())
}

fn require_registered(expected: &Schema, actual: &Schema, reason: &str) -> Result<()> {
    for (name, sql) in &expected.modules {
        match actual.modules.get(name) {
            None => return Err(conflict(name, reason)),
            Some(other) if other != sql => {
                return Err(conflict(name, "different module definitions"));
            }
            _ => {}
        }
    }
    for (name, table) in &expected.models {
        let other = actual
            .models
            .get(name)
            .ok_or_else(|| conflict(name, reason))?;
        require_table(name, table, other, reason)?;
    }
    Ok(())
}

fn require_table(model: &str, expected: &Table, actual: &Table, reason: &str) -> Result<()> {
    if expected.name != actual.name || expected.scope != actual.scope {
        return Err(conflict(model, "different table or scope"));
    }
    for (kind, wanted, present) in [
        ("INDEX", &expected.indexes, &actual.indexes),
        ("UNIQUE", &expected.unique, &actual.unique),
    ] {
        if let Some(key) = wanted.iter().find(|key| !present.contains(key)) {
            return Err(conflict(
                &format!("{model} {kind}({})", key.join(", ")),
                reason,
            ));
        }
    }
    if let Some(key) = expected
        .conditional_unique
        .iter()
        .find(|key| !actual.conditional_unique.contains(key))
    {
        return Err(conflict(
            &format!(
                "{model} UNIQUE({}) WHERE {}",
                key.columns.join(", "),
                key.predicate.sql()
            ),
            reason,
        ));
    }
    if let Some(rule) = expected
        .checks
        .iter()
        .find(|rule| !actual.checks.contains(rule))
    {
        return Err(conflict(&format!("{model} CHECK {}", rule.sql()), reason));
    }
    for column in &expected.columns {
        let name = &column.name;
        let why = match actual.columns.iter().find(|other| other.name == *name) {
            None => reason,
            Some(other) if column.unique != other.unique => "different column UNIQUE declarations",
            Some(other) if column != other => "different column definitions",
            _ => continue,
        };
        return Err(conflict(&format!("{model}.{name}"), why));
    }
    Ok(())
}
