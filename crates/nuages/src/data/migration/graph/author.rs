//! Author an app in isolation, without committing pending storage changes
//! from unrelated apps or rewriting an already deployed numbered file.
use super::super::{Change, History, MigrationDraft};
use super::{
    AppMigration, BTreeMap, BTreeSet, Dependency, Error, File, MigrationId, MigrationNode,
    Migrations, PathBuf, Previous, Result, Schema, Source, Stored,
    compile::{Frontier, owner},
};
use sha2::{Digest, Sha256};
use std::{fs, io::Write};

fn different<T: Eq + Clone>(
    left: &BTreeMap<String, T>,
    right: &BTreeMap<String, T>,
) -> BTreeMap<String, T> {
    left.iter()
        .filter(|(k, v)| right.get(*k) != Some(*v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn difference(left: &Schema, right: &Schema) -> Schema {
    Schema {
        modules: different(&left.modules, &right.modules),
        models: different(&left.models, &right.models),
    }
}

impl Source {
    fn dependencies(
        &self,
        spec: &AppMigration,
        required: BTreeSet<MigrationId>,
    ) -> Result<Vec<Dependency>> {
        let mut parents: BTreeSet<_> = self
            .heads()
            .remove(&spec.id.app)
            .unwrap_or_default()
            .into_iter()
            .map(|name| MigrationId::new(&spec.id.app, &name))
            .collect();
        if spec.join != (parents.len() > 1) {
            return Err(Error::Schema(format!(
                "{} needs --join only when its app has multiple independent heads",
                spec.id
            )));
        }
        for id in &spec.dependencies {
            id.validate()?;
            if !self.files.contains_key(id) {
                return Err(Error::Schema(format!(
                    "{} requires missing app migration {id}",
                    spec.id
                )));
            }
            if id.app != spec.id.app {
                parents.insert(id.clone());
            }
        }
        // Keep explicitly named cross-app edges. Omit inferred transitive
        // dependencies already pinned through the current app's heads.
        let mut covered = parents.clone();
        for id in &parents {
            covered.extend(self.ancestors(id));
        }
        parents.extend(required.difference(&covered).cloned());
        Ok(parents
            .into_iter()
            .map(|id| Dependency {
                checksum: self.files[&id].checksum.clone(),
                id,
            })
            .collect())
    }
}

impl Migrations {
    /// Preview an app migration without writing a file or opening a database.
    pub fn preview_app(&self, spec: &AppMigration) -> Result<Option<MigrationNode>> {
        Ok(self.app_draft(spec)?.map(|(node, _)| node))
    }

    /// Record one app migration, preserving the numbered prefix and sibling
    /// files. No storage changes returns None. Existing names are never reused.
    pub fn make_app(&self, spec: &AppMigration) -> Result<Option<PathBuf>> {
        let Some((node, contents)) = self.app_draft(spec)? else {
            return Ok(None);
        };
        let path = self.path.join(node.id.relative());
        let dir = path.parent().ok_or(Error::Internal)?;
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&contents)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&path).map_err(|err| err.error)?;
        Ok(Some(path))
    }

    /// Review pending declarations in this app only, preserving its predecessors
    /// and ownership boundaries. Supply a new identity without upgrades or data.
    pub fn review_app_draft(&self, spec: &AppMigration) -> Result<MigrationDraft> {
        if spec.join || spec.data.is_some() || !spec.upgrades.is_empty() {
            return Err(Error::Invalid(
                "review schema decisions before specifying upgrades, data or a join",
            ));
        }
        let (history, source, after) = self.app_inputs(spec)?;
        // Invalid dependencies must not be mistaken for schema decisions.
        source.dependencies(spec, BTreeSet::new())?;
        let operations = match after.changes_from(&history.latest) {
            Ok(operations) => operations,
            Err(error) => return MigrationDraft::blocked(&history.latest, &after, error),
        };
        let draft = self.finish_app_draft(spec, &history, source, after, operations)?;
        Ok(MigrationDraft::automatic(
            draft.map(|(node, _)| node.changes),
        ))
    }

    fn app_inputs(&self, spec: &AppMigration) -> Result<(History, Source, Schema)> {
        spec.id.validate()?;
        if (spec.join && spec.data.is_some())
            || ((spec.join || spec.data.is_some()) && !spec.upgrades.is_empty())
        {
            return Err(Error::Invalid(
                "record data, schema changes and branch joins separately",
            ));
        }
        let mut history = self.graph_history(false)?;
        let source = history.graph.take().map(|g| *g).unwrap_or_else(|| Source {
            base: history.entries.len(),
            ..Source::default()
        });
        if source.files.contains_key(&spec.id) {
            return Err(Error::Schema(format!(
                "app migration {} already exists",
                spec.id
            )));
        }
        let before = &history.latest;
        let mut after = before.clone();
        let declared = self.schema()?;
        let app = &spec.id.app;
        if app != "nuages"
            && spec.data.is_none()
            && !spec.join
            && !before
                .models
                .keys()
                .chain(declared.models.keys())
                .any(|label| owner(label) == app)
        {
            return Err(Error::Schema(format!("unknown storage app {app}")));
        }
        if app == "nuages" {
            after.modules = declared.modules;
        }
        after.models.retain(|label, _| owner(label) != app);
        after.models.extend(
            declared
                .models
                .into_iter()
                .filter(|(label, _)| owner(label) == app),
        );
        if spec.upgrades.is_empty() {
            after.align(before);
        }
        after.catalog().map_err(|error| Error::Schema(format!(
            "cannot record {}: {error}. Record referenced apps first, including nuages for framework modules", spec.id
        )))?;
        Ok((history, source, after))
    }

    fn app_draft(&self, spec: &AppMigration) -> Result<Option<(MigrationNode, Vec<u8>)>> {
        let (history, source, mut after) = self.app_inputs(spec)?;
        let before = &history.latest;
        let app = &spec.id.app;
        let operations = if spec.join || spec.data.is_some() {
            if before != &after {
                return Err(Error::Schema(format!(
                    "the {app} declarations must match the recorded schema before a join or data migration"
                )));
            }
            match &spec.data {
                Some((name, version)) => vec![self.program(name, *version)?.operation()],
                None => Vec::new(),
            }
        } else if spec.upgrades.is_empty() {
            after.changes_from(before)?
        } else {
            super::super::upgrade::requested(before, &mut after, &spec.upgrades)?
        };
        self.finish_app_draft(spec, &history, source, after, operations)
    }

    fn finish_app_draft(
        &self,
        spec: &AppMigration,
        history: &History,
        mut source: Source,
        after: Schema,
        operations: Vec<Change>,
    ) -> Result<Option<(MigrationNode, Vec<u8>)>> {
        let before = &history.latest;
        if operations.is_empty() && !spec.join {
            if spec.dependencies.is_empty() {
                return Ok(None);
            }
            return Err(Error::Invalid("no app changes to attach dependencies to"));
        }
        let program = if spec.data.is_some() {
            Some(self.resolve_program(history, &operations)?)
        } else {
            None
        };
        let mut file = File {
            format: 1,
            id: spec.id.clone(),
            prefix: source.base.checked_sub(1).map(|i| Previous {
                id: source.base,
                checksum: history.entries[i].1.clone(),
            }),
            dependencies: Vec::new(),
            before: difference(before, &after),
            after: difference(&after, before),
            operations,
            join: spec.join,
        };
        let mut frontier = Frontier::default();
        for id in &source.order {
            frontier.record(&source.files[id].file)?;
        }
        file.dependencies =
            source.dependencies(spec, frontier.required(&file, program.as_ref()))?;
        let mut bytes = serde_json::to_vec_pretty(&file)?;
        bytes.push(b'\n');
        // Reject a generated file exceeding the reader's nesting depth.
        let file: File = serde_json::from_slice(&bytes)?;
        let entry = file.replay(history, program)?;
        let checksum = hex::encode(Sha256::digest(&bytes));
        source
            .files
            .insert(spec.id.clone(), Stored { file, checksum });
        source.sort()?;
        Ok(Some((source.files[&spec.id].preview(&entry)?, bytes)))
    }
}
