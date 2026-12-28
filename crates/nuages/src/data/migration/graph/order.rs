//! One order for fresh installations, many valid installed prefixes.
//! A database contributes only candidate identities, never operations.
use super::{BTreeMap, BTreeSet, Error, File, History, MigrationId, Result, Source, Stored};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

impl Source {
    pub(super) fn read(root: &Path, history: &History) -> Result<Self> {
        let mut source = Self {
            base: history.entries.len(),
            ..Self::default()
        };
        let dir = root.join("apps");
        if !dir.try_exists()? {
            return Ok(source);
        }
        if !dir.symlink_metadata()?.is_dir() {
            return Err(Error::Schema(
                "expected a regular migrations/apps directory".into(),
            ));
        }
        let prefix = history.previous();
        for app in fs::read_dir(dir)? {
            let app = app?;
            if !app.file_type()?.is_dir() {
                if app.file_type()?.is_symlink()
                    || app.path().extension().is_some_and(|e| e == "json")
                {
                    return Err(Error::Schema(
                        "expected migrations/apps/<app>/<name>.json".into(),
                    ));
                }
                continue;
            }
            for entry in fs::read_dir(app.path())? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "json") {
                    continue;
                }
                if !entry.file_type()?.is_file() {
                    return Err(Error::Schema(
                        "expected a regular app migration file".into(),
                    ));
                }
                let bytes = fs::read(&path)?;
                let file: File = serde_json::from_slice(&bytes).map_err(|e| {
                    Error::Schema(format!("invalid app migration {}: {e}", path.display()))
                })?;
                file.id.validate()?;
                if file.format != 1 || root.join(file.id.relative()) != path {
                    return Err(Error::Schema(format!(
                        "invalid app migration path or format for {}",
                        file.id
                    )));
                }
                if file.prefix != prefix {
                    return Err(Error::Schema(format!(
                        "{} requires the original numbered migration prefix. Restore its exact files",
                        file.id
                    )));
                }
                let id = file.id.clone();
                let stored = Stored {
                    file,
                    checksum: hex::encode(Sha256::digest(bytes)),
                };
                if source.files.insert(id.clone(), stored).is_some() {
                    return Err(Error::Schema(format!("duplicate app migration {id}")));
                }
            }
        }
        source.sort()?;
        Ok(source)
    }

    /// Check topology before checksums so that an edited edge that creates
    /// a cycle reports the cycle, even though a file hash also changed.
    pub(super) fn sort(&mut self) -> Result<()> {
        let mut children: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let mut remaining = BTreeMap::new();
        let mut ready = BTreeSet::new();
        for (id, stored) in &self.files {
            let mut parents = BTreeSet::new();
            for dep in &stored.file.dependencies {
                dep.id.validate()?;
                if !self.files.contains_key(&dep.id) {
                    return Err(Error::Schema(format!(
                        "{id} requires missing app migration {}",
                        dep.id
                    )));
                }
                if !parents.insert(&dep.id) {
                    return Err(Error::Schema(format!(
                        "duplicate dependency {} on {id}",
                        dep.id
                    )));
                }
                children.entry(&dep.id).or_default().push(id);
            }
            if parents.is_empty() {
                ready.insert(id);
            } else {
                remaining.insert(id, parents.len());
            }
        }
        self.order.clear();
        while let Some(id) = ready.pop_first() {
            self.order.push(id.clone());
            for child in children.remove(id).unwrap_or_default() {
                let count = remaining.get_mut(child).ok_or(Error::Internal)?;
                *count -= 1;
                if *count == 0 {
                    remaining.remove(child);
                    ready.insert(child);
                }
            }
        }
        if !remaining.is_empty() {
            let blocked = remaining
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Schema(format!(
                "app migration dependency cycle blocks {blocked}"
            )));
        }
        for (id, stored) in &self.files {
            let mut local = 0;
            for dep in &stored.file.dependencies {
                if self.files[&dep.id].checksum != dep.checksum {
                    return Err(Error::Schema(format!(
                        "dependency {} of {id} changed. Restore the original file",
                        dep.id
                    )));
                }
                local += usize::from(dep.id.app == id.app);
            }
            if stored.file.join != (local >= 2)
                || stored.file.join != stored.file.operations.is_empty()
            {
                return Err(Error::Schema(format!(
                    "{id} must record changes with at most one local parent or explicitly join multiple heads"
                )));
            }
            if stored.file.join {
                let parents: BTreeSet<_> = stored
                    .file
                    .dependencies
                    .iter()
                    .filter(|d| d.id.app == id.app)
                    .map(|d| d.id.clone())
                    .collect();
                for parent in &parents {
                    if !self.ancestors(parent).is_disjoint(&parents) {
                        return Err(Error::Schema(format!("{id} must join independent heads")));
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn ancestors(&self, id: &MigrationId) -> BTreeSet<MigrationId> {
        let mut result = BTreeSet::new();
        let mut pending = vec![id];
        while let Some(current) = pending.pop() {
            for dep in &self.files[current].file.dependencies {
                if result.insert(dep.id.clone()) {
                    pending.push(&dep.id);
                }
            }
        }
        result
    }

    pub(super) fn heads(&self) -> BTreeMap<String, Vec<String>> {
        let mut leaves: BTreeSet<_> = self.files.keys().collect();
        for stored in self.files.values() {
            for dep in &stored.file.dependencies {
                if dep.id.app == stored.file.id.app {
                    leaves.remove(&dep.id);
                }
            }
        }
        let mut heads: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for id in leaves {
            heads
                .entry(id.app.clone())
                .or_default()
                .push(id.name.clone());
        }
        heads
    }

    pub(super) fn require_joined(&self) -> Result<()> {
        for (app, heads) in self.heads() {
            if heads.len() > 1 {
                return Err(Error::Schema(format!(
                    "{app} has multiple migration heads ({}). Review migrations graph and record migrations make --app {app} --name NAME --join",
                    heads.join(", ")
                )));
            }
        }
        Ok(())
    }

    fn installed(&self, rows: Vec<(i64, String)>) -> Result<Vec<MigrationId>> {
        let files: BTreeMap<_, _> = self.files.iter().map(|(id, f)| (&f.checksum, id)).collect();
        let mut applied = BTreeSet::new();
        let mut order = Vec::new();
        for (position, checksum) in rows {
            let id = files.get(&checksum).copied().ok_or_else(|| {
                Error::Schema(format!(
                    "migration {position} has an unknown app checksum. Restore the exact deployed files"
                ))
            })?;
            if position != (self.base + order.len() + 1) as i64 || !applied.insert(id) {
                return Err(Error::Schema(format!(
                    "invalid app migration position for {id}"
                )));
            }
            for parent in &self.files[id].file.dependencies {
                if !applied.contains(&parent.id) {
                    return Err(Error::Schema(format!(
                        "installed app migration {id} precedes its prerequisite {}",
                        parent.id
                    )));
                }
            }
            order.push(id.clone());
        }
        Ok(order)
    }
}

impl History {
    /// Includes an interrupted MySQL row. Its checksum pins the next
    /// operation even when a newly added, unrelated app sorts before it.
    /// The engine will still compare every record, step and live object.
    pub(in crate::data::migration) fn bind_apps(
        mut self,
        rows: Vec<(i64, String)>,
    ) -> Result<Self> {
        let Some(mut source) = self.graph.take() else {
            return Ok(self);
        };
        let installed = source.installed(rows)?;
        if !source.order.starts_with(&installed) {
            let applied: BTreeSet<_> = installed.iter().cloned().collect();
            let mut order = installed;
            order.extend(
                source
                    .order
                    .iter()
                    .filter(|n| !applied.contains(*n))
                    .cloned(),
            );
            let programs: BTreeMap<_, _> = source
                .order
                .iter()
                .cloned()
                .zip(self.entries.drain(source.base..))
                .filter_map(|(id, (entry, _))| entry.program.map(|p| (id, p)))
                .collect();
            self.latest = self
                .entries
                .last()
                .map(|(entry, _)| entry.after.clone())
                .unwrap_or_default();
            source.order = order;
            // The ordinary compiler already verified each historical
            // callback. Reuse those bindings without reopening source files.
            source.compile(&mut self, &|_, file| {
                programs.get(&file.id).cloned().ok_or(Error::Internal)
            })?;
        }
        self.graph = Some(source);
        Ok(self)
    }
}
