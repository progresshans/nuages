//! Branches retain the exact bytes of the source prefix. A merge appends
//! ordinary migrations at the local tip, never a second live predecessor.
use super::{
    Change, Error, History, Migration, Migrations, Result, Schema, conflict, require_registered,
    reversible,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

impl Migrations {
    /// Preview a sequence of additions and independent key/CHECK steps.
    /// Rebase on the installed side, retaining the incoming file boundaries.
    pub fn preview_ordered_merge(&self, source: impl AsRef<Path>) -> Result<String> {
        Ok(self.ordered(source.as_ref())?.0)
    }

    /// Revalidate both histories before publishing ordinary, append-only
    /// files. A retry after an interrupted publication skips completed steps.
    pub fn merge_ordered_from(&self, source: impl AsRef<Path>) -> Result<Vec<PathBuf>> {
        let (_, planned) = self.ordered(source.as_ref())?;
        planned.iter().map(|file| self.append(file)).collect()
    }

    fn ordered(&self, source: &Path) -> Result<(String, Vec<Migration>)> {
        let (local, incoming, common, preview) = self.branches(source)?;
        self.ordered_files(&local, &incoming, common, preview)
    }

    pub(super) fn ordered_files(
        &self,
        local: &History,
        incoming: &History,
        common: usize,
        mut preview: String,
    ) -> Result<(String, Vec<Migration>)> {
        let retained = &local.entries[common..];
        let proposed = &incoming.entries[common..];
        reversible::independent_sequence(proposed)?;
        let mut union = local.latest.clone();
        let mut parent = local.previous().ok_or(Error::Internal)?;
        let mut files = Vec::new();
        for (entry, _) in proposed {
            let before = union.clone();
            if entry.reversible {
                reversible::combine(retained, entry, &mut union)?;
            } else {
                additions(local, entry, &mut union)?;
            }
            let operations = union.changes_from(&before)?;
            if operations.is_empty() {
                preview.push_str(&format!("Incoming {:06} already present.\n", entry.id));
                continue;
            }
            let version = if entry.reversible { entry.version } else { 2 };
            if operations
                .iter()
                .any(|op| op.reversible_version() != entry.reversible.then_some(version))
            {
                return Err(conflict(
                    &format!("Incoming {:06}", entry.id),
                    "operation kind changed during merge",
                ));
            }
            union.catalog()?;
            let file = Migration {
                id: parent.id + 1,
                version,
                parent: Some(parent),
                before,
                after: union.clone(),
                operations,
                statements: vec![],
                #[cfg(feature = "sqlite")]
                script: vec![],
                reversible: entry.reversible,
                program: None,
            };
            file.check_for_write()?;
            preview.push_str(&format!(
                "Incoming {:06} -> Append {:06}.json\n",
                entry.id, file.id
            ));
            if file.reversible {
                reversible::preview(&file, &mut preview)?;
            } else {
                for change in &file.operations {
                    match change {
                        Change::CreateTable { model } => {
                            preview.push_str(&format!("  Create table for {model}\n"))
                        }
                        Change::AddColumn { model, column } => {
                            preview.push_str(&format!("  Add column {model}.{column}\n"))
                        }
                        _ => return Err(Error::Internal),
                    }
                }
            }
            parent = super::super::Previous {
                id: file.id,
                checksum: hex::encode(Sha256::digest(file.encoded()?)),
            };
            files.push(file);
        }
        let mut registered = self.schema()?;
        registered.align(&union);
        if union != registered {
            require_registered(&union, &registered, "missing from the app")?;
            require_registered(&registered, &union, "not in either history")?;
            return Err(Error::Schema(
                "merged declarations do not match the app".into(),
            ));
        }
        if files.is_empty() {
            preview.push_str("No missing changes.\n");
        }
        Ok((preview, files))
    }
}

fn additions(local: &History, entry: &Migration, union: &mut Schema) -> Result<()> {
    for change in &entry.operations {
        match change {
            Change::AddColumn { model, column } => {
                let table = union.models.get_mut(model).ok_or(Error::Internal)?;
                let incoming = entry.after.models[model].column(column)?;
                match table
                    .columns
                    .iter()
                    .find(|f| f.name.eq_ignore_ascii_case(column))
                {
                    Some(field) if field != incoming => {
                        let original = local
                            .entries
                            .iter()
                            .find(|(file, _)| file.operations.contains(change));
                        if !original.is_some_and(|(file, _)| {
                            file.after.models[model].columns.contains(incoming)
                        }) {
                            return Err(conflict(
                                &format!("{model}.{column}"),
                                "different added columns",
                            ));
                        }
                    }
                    Some(_) => {}
                    None => table.columns.push(incoming.clone()),
                }
            }
            Change::CreateTable { model } => {
                let table = &entry.after.models[model];
                if union.models.contains_key(model) {
                    let original = local
                        .entries
                        .iter()
                        .find(|(file, _)| file.operations.contains(change));
                    if !original
                        .is_some_and(|(file, _)| file.after.models.get(model) == Some(table))
                    {
                        return Err(conflict(model, "different initial table definitions"));
                    }
                } else {
                    union.models.insert(model.clone(), table.clone());
                }
            }
            Change::AddModule { name } => {
                return Err(conflict(
                    name,
                    "apply module SQL in its original history before merging model files",
                ));
            }
            _ => return Err(Error::Internal),
        }
    }
    Ok(())
}
