//! An optional replacement for a verified prefix, never a rewrite of the
//! original files. A compact database records the terminal logical ID as
//! its first row; later migrations and application targets keep their IDs.
mod select;
#[cfg(test)]
pub(super) mod tests;

use super::{Change, Error, History, Migration, Migrations, Result, Schema};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Replacements {
    checksums: BTreeMap<usize, String>,
    prefer: bool,
    // Names from the replaced prefix must stay in drift checks even if the
    // compact DDL never creates the retired tables.
    pub(super) retired: BTreeSet<String>,
}

#[derive(Serialize)]
struct Skipped<'a> {
    id: usize,
    name: &'a str,
    version: u32,
}

// No executable SQL or copied application values. The exact prefix commits
// to all stored definitions and program registrations, including defaults.
#[derive(Serialize)]
struct Manifest<'a> {
    format: u32,
    through: usize,
    replaces: Vec<&'a str>,
    skipped_on_empty: Vec<Skipped<'a>>,
    create: Vec<Change>,
}

impl Migrations {
    /// Return the exact JSON to review before [Self::squash]. The prefix is
    /// inclusive, from migration 1 through the specified migration ID.
    /// No database connection is made and no files are written.
    pub fn preview_squash(&self, through: usize) -> Result<String> {
        self.ready()?.manifest(through)
    }

    /// Add a reviewed empty-install path without replacing the original
    /// migrations. Keep the originals, their callbacks and this manifest
    /// in source control. An existing file is never overwritten.
    pub fn squash(&self, through: usize) -> Result<PathBuf> {
        let contents = self.preview_squash(through)?;
        let dir = self.path.join("squash");
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{through:06}.json"));
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        file.write_all(contents.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&path).map_err(|e| e.error)?;
        Ok(path)
    }

    pub(crate) fn squashed(&self) -> Self {
        let mut migrations = self.clone();
        migrations.prefer_squash = true;
        migrations
    }
}

impl History {
    pub(super) fn squashes(&self) -> impl DoubleEndedIterator<Item = (usize, &str)> {
        self.replacements
            .checksums
            .iter()
            .map(|(&id, digest)| (id, digest.as_str()))
    }

    fn manifest(&self, through: usize) -> Result<String> {
        self.numbered_target(through)?;
        if through < 2 || through > self.entries.len() {
            return Err(Error::Schema(format!(
                "a squash needs at least two existing migrations, latest is {}",
                self.entries.len()
            )));
        }
        let mut skipped_on_empty = Vec::new();
        let prefix = &self.entries[..through];
        for (entry, _) in prefix {
            if let [Change::Data { name, version, .. }] = entry.operations.as_slice() {
                if !entry.program.as_ref().is_some_and(|p| p.skip_empty) {
                    return Err(Error::Schema(format!(
                        "cannot squash migration {:06} ({name} v{version}). Keep seeds outside the prefix. Mark only existing-row transformations with skip_on_empty()",
                        entry.id
                    )));
                }
                skipped_on_empty.push(Skipped {
                    id: entry.id,
                    name,
                    version: *version,
                });
            }
        }
        let endpoint = &prefix[through - 1].0.after;
        let create = endpoint.changes_from(&Schema::default())?;
        if create.is_empty() {
            return Err(Error::Schema(
                "a squash must install a nonempty schema".into(),
            ));
        }
        let manifest = Manifest {
            format: 1,
            through,
            replaces: prefix.iter().map(|(_, digest)| digest.as_str()).collect(),
            skipped_on_empty,
            create,
        };
        let mut contents = serde_json::to_string_pretty(&manifest)?;
        contents.push('\n');
        Ok(contents)
    }

    pub(super) fn read_squashes(&mut self, root: &Path, prefer: bool) -> Result<()> {
        self.replacements.prefer = prefer;
        let dir = root.join("squash");
        if dir.try_exists()? {
            if !dir.symlink_metadata()?.is_dir() {
                return Err(Error::Schema(
                    "expected a regular migrations/squash directory".into(),
                ));
            }
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let invalid = || {
                    Error::Schema(format!(
                        "invalid squash {}. Restore the reviewed manifest and original prefix",
                        path.display()
                    ))
                };
                let through = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<usize>().ok())
                    .ok_or_else(invalid)?;
                if !entry.file_type()?.is_file() || path != dir.join(format!("{through:06}.json")) {
                    return Err(invalid());
                }
                let bytes = fs::read(path.as_path())?;
                if self.manifest(through)?.as_bytes() != bytes {
                    return Err(invalid());
                }
                self.replacements
                    .checksums
                    .insert(through, hex::encode(Sha256::digest(bytes)));
            }
        }
        if prefer && self.replacements.checksums.is_empty() {
            return Err(Error::Schema(
                "no reviewed squash. Run migrations squash <through> and review it before --write"
                    .into(),
            ));
        }
        Ok(())
    }

    fn select(mut self, first: Option<i64>) -> Result<Self> {
        // The first recorded ID also selects the original plan after an
        // interrupted MySQL install. A newer manifest must never supersede it.
        let through = match first {
            Some(1) if self.replacements.prefer => {
                return Err(Error::Schema(
                    "this database uses the original history. Use ordinary migrations apply".into(),
                ));
            }
            Some(1) => return Ok(self),
            Some(id) => {
                usize::try_from(id).map_err(|_| Error::Schema("invalid migration ID".into()))?
            }
            None if !self.replacements.prefer => return Ok(self),
            None => self.squashes().next_back().ok_or(Error::Internal)?.0,
        };
        let checksum = self
            .replacements
            .checksums
            .remove(&through)
            .ok_or_else(|| {
                Error::Schema(format!("missing reviewed squash ending at {through:06}"))
            })?;
        let after = self.entries[through - 1].0.after.clone();
        for (entry, _) in self.entries.drain(..through) {
            for op in &entry.operations {
                if let Change::RenameModel { from, .. } | Change::DropTable { model: from } = op {
                    self.replacements
                        .retired
                        .insert(entry.before.models[from].name.clone());
                }
            }
        }
        let before = Schema::default();
        let operations = after.changes_from(&before)?;
        let initial = Migration {
            version: 2,
            id: through,
            parent: None,
            before,
            after,
            operations,
            statements: Vec::new(),
            #[cfg(feature = "sqlite")]
            script: Vec::new(),
            reversible: false,
            program: None,
        };
        #[cfg(feature = "sqlite")]
        let initial = {
            let mut initial = initial;
            initial.script = super::sqlite::compile(&initial)?;
            initial
        };
        self.entries.insert(0, (initial, checksum));
        Ok(self)
    }
}

pub(super) fn notice(through: usize) -> String {
    format!(
        "-- Squashed installation through {through:06}. Earlier steps were replaced by one schema creation.\n"
    )
}

// The execution vector is dense. CLI targets refer to original logical IDs.
pub(super) fn steps(
    first: usize,
    count: usize,
    length: usize,
    target: Option<usize>,
    reverse: bool,
) -> Result<std::ops::Range<usize>> {
    let offset = first.saturating_sub(1);
    let current = if count == 0 { 0 } else { count + offset };
    let range = super::target::steps(current, length + offset, target, reverse)?;
    if offset != 0 && ((reverse && range.start < first) || (!reverse && range.end < first)) {
        return Err(Error::Schema(format!(
            "migration {first:06} is an irreversible squashed install. Restore an earlier backup to cross this boundary"
        )));
    }
    Ok(range.start.saturating_sub(offset)..range.end.saturating_sub(offset))
}
