//! Join unapplied additions on top of the local chain. The incoming branch
//! provides evidence of intent. The registered app is the source of DDL.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use super::{Change, History, Migration, Migrations, Schema, Table};
use crate::{Error, Result};

#[cfg(test)]
mod tests;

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

    /// Recheck an unapplied branch and append its missing additions in one
    /// migration. Register the combined models first. Existing files on both
    /// branches are preserved. Returns `None` when everything is present.
    ///
    /// Pass a migration directory, not a project root. Keep the history
    /// already applied to the target database on the local side.
    pub fn merge_from(&self, source: impl AsRef<Path>) -> Result<Option<PathBuf>> {
        self.merge_plan(source.as_ref())?
            .file
            .map(|file| self.append(&file))
            .transpose()
    }

    fn merge_plan(&self, source: &Path) -> Result<Merge> {
        if !source.is_dir() {
            return Err(Error::Schema(
                "supply the incoming migrations directory".into(),
            ));
        }
        let local = self.history()?;
        let incoming = Self::new(source).history()?;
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
        let (base, checksum) = &local.entries[common - 1];
        let mut preview = format!("Common {common:06} {checksum}\n");
        for (side, branch) in [("Local", &local), ("Incoming", &incoming)] {
            let tip = branch.previous().ok_or(Error::Internal)?;
            preview.push_str(&format!("{side} {:06} {}\n", tip.id, tip.checksum));
            additions_only(branch, common, side)?;
        }

        let mut union = local.latest.clone();
        combine(&base.after, &mut union, &incoming.latest)?;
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

        ensure_module_order(&incoming.entries[common..], &operations)?;
        let id = local.entries.len() + 1;
        preview.push_str(&format!("Append {id:06}.json\n"));
        for op in &operations {
            let action = match op {
                Change::AddModule { name } => format!("Add module {name}"),
                Change::CreateTable { model } => format!("Create table for {model}"),
                Change::AddColumn { model, column } => format!("Add column {model}.{column}"),
                _ => return Err(Error::Schema("merge requires additive changes".into())),
            };
            preview.push_str(&format!("  {action}\n"));
        }
        let file = Migration {
            version: 2,
            id,
            parent: local.previous(),
            before: local.latest,
            after,
            operations,
            statements: vec![],
            #[cfg(feature = "sqlite")]
            script: vec![],
            reversible: false,
        };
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
fn additions_only(branch: &History, common: usize, side: &str) -> Result<()> {
    for (entry, _) in &branch.entries[common..] {
        if !matches!(entry.version, 1 | 2) {
            let location = entry
                .operations
                .iter()
                .find_map(|change| match change {
                    Change::Transform { model, edits } => edits
                        .first()
                        .map(|edit| format!(" at {model}.{}", edit.destination())),
                    _ => None,
                })
                .unwrap_or_default();
            return Err(Error::Schema(format!(
                "{side} migration {:06}{location} requires manual ordering, only additive histories can be merged",
                entry.id
            )));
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
    if expected.name != actual.name
        || expected.scope != actual.scope
        || expected.indexes != actual.indexes
        || expected.unique != actual.unique
        || expected.checks != actual.checks
    {
        return Err(conflict(
            model,
            "different table, scope, keys or CHECK constraints",
        ));
    }
    for column in &expected.columns {
        let name = &column.name;
        let why = match actual.columns.iter().find(|other| other.name == *name) {
            None => reason,
            Some(other) if column != other => "different column definitions",
            _ => continue,
        };
        return Err(conflict(&format!("{model}.{name}"), why));
    }
    Ok(())
}
