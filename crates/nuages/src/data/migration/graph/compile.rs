//! Compare sparse operations against the evolving full schema. An edge
//! cannot be replaced by lucky alphabetical order on one developer's DB.
use super::super::{DataMigration, identity, removal, schema::module_object, upgrade};
use super::{
    BTreeMap, BTreeSet, Change, Error, File, History, Migration, MigrationId, Result, Source,
};

pub(super) fn owner(label: &str) -> &str {
    label.split_once('.').map_or("app", |(app, _)| app)
}

fn patch<T: Clone + Eq>(
    current: &mut BTreeMap<String, T>,
    before: &BTreeMap<String, T>,
    after: &BTreeMap<String, T>,
) -> Result<()> {
    for (name, old) in before {
        if current.remove(name).as_ref() != Some(old) || after.get(name) == Some(old) {
            return Err(Error::Schema(format!(
                "conflicting app migration edits to {name}"
            )));
        }
    }
    for (name, new) in after {
        if current.insert(name.clone(), new.clone()).is_some() {
            return Err(Error::Schema(format!(
                "duplicate app migration creation of {name}"
            )));
        }
    }
    Ok(())
}

impl File {
    fn labels(&self) -> impl Iterator<Item = &String> {
        self.before.models.keys().chain(self.after.models.keys())
    }

    fn references(&self) -> impl Iterator<Item = &String> {
        self.before
            .models
            .values()
            .chain(self.after.models.values())
            .flat_map(|table| {
                table
                    .columns
                    .iter()
                    .filter_map(|column| column.target.as_ref())
            })
    }

    /// A data callback may observe several apps. Later changes to any
    /// declared input must be ordered after that historical invocation.
    fn touches(&self) -> impl Iterator<Item = &String> {
        let data = match self.operations.as_slice() {
            [Change::Data { models, .. }] => models.as_slice(),
            _ => &[],
        };
        self.labels().chain(data)
    }

    fn removed(&self) -> impl Iterator<Item = &String> {
        self.before
            .models
            .values()
            .filter(|old| !self.after.models.values().any(|new| new.name == old.name))
            .map(|old| &old.name)
    }

    pub(super) fn apply_delta(&self, after: &mut super::Schema) -> Result<()> {
        patch(&mut after.models, &self.before.models, &self.after.models)?;
        patch(
            &mut after.modules,
            &self.before.modules,
            &self.after.modules,
        )?;
        Ok(())
    }

    pub(super) fn replay(
        &self,
        history: &History,
        program: Option<DataMigration>,
    ) -> Result<Migration> {
        if self.labels().any(|label| owner(label) != self.id.app)
            || (self.id.app != "nuages"
                && (!self.before.modules.is_empty() || !self.after.modules.is_empty()))
        {
            return Err(Error::Schema(format!(
                "{} edits storage owned by another app",
                self.id
            )));
        }
        let before = &history.latest;
        let mut after = before.clone();
        self.apply_delta(&mut after)?;
        after.catalog()?;
        let changes = &self.operations;
        let reversible = changes.first().and_then(Change::reversible_version);
        let (version, valid) = match changes.first() {
            None => (9, self.join && &after == before),
            Some(Change::Data { .. }) => (7, program.is_some() && &after == before),
            Some(Change::DropColumn { .. } | Change::DropTable { .. }) => {
                (8, removal::replay(before, &after, changes)?)
            }
            Some(Change::RenameModel { .. }) => (6, identity::replay(before, &after, changes)?),
            Some(Change::Transform { .. }) => (3, upgrade::replay(before, &after, changes)?),
            Some(_) => (
                reversible.unwrap_or(2),
                after.changes_from(before)? == *changes,
            ),
        };
        if !valid
            || changes
                .iter()
                .any(|op| op.reversible_version() != reversible)
        {
            return Err(Error::Schema(format!("invalid operations for {}", self.id)));
        }
        let entry = Migration {
            version,
            id: history.entries.len() + 1,
            parent: history.previous(),
            before: before.clone(),
            after,
            operations: changes.clone(),
            statements: Vec::new(),
            #[cfg(feature = "sqlite")]
            script: Vec::new(),
            reversible: self.join || reversible.is_some(),
            program,
        };
        Self::prepare(entry)
    }

    pub(super) fn inverse(&self, history: &History, position: usize) -> Result<Migration> {
        let (original, _) = history.entries.get(position - 1).ok_or(Error::Internal)?;
        if !original.reversible {
            return Err(Error::Schema(format!(
                "app migration {} is irreversible. Restore a verified backup before rolling back this change",
                self.id
            )));
        }
        let mut after = history.latest.clone();
        // Only restore the affected storage definitions. A later unrelated
        // report table or index must survive with its original journal row.
        patch(&mut after.models, &self.after.models, &self.before.models)?;
        patch(
            &mut after.modules,
            &self.after.modules,
            &self.before.modules,
        )?;
        after.catalog()?;
        let program = original
            .program
            .as_ref()
            .map(DataMigration::inverse_binding)
            .transpose()?;
        let operations = match &program {
            Some(program) => vec![program.operation()],
            None => after.changes_from(&history.latest)?,
        };
        Self::prepare(Migration {
            version: original.version,
            id: history.entries.len() + 1,
            parent: history.previous(),
            before: history.latest.clone(),
            after,
            operations,
            statements: Vec::new(),
            #[cfg(feature = "sqlite")]
            script: Vec::new(),
            reversible: false,
            program,
        })
    }

    fn prepare(entry: Migration) -> Result<Migration> {
        entry.check_for_write()?;
        #[cfg(feature = "sqlite")]
        let entry = {
            let mut entry = entry;
            entry.script = super::super::sqlite::compile(&entry)?;
            entry
        };
        Ok(entry)
    }
}

/// Track model revisions separately from physical table lifetimes.
/// A foreign key needs its table's creation, not a later unrelated index.
#[derive(Default)]
pub(super) struct Frontier {
    models: BTreeMap<String, MigrationId>,
    tables: BTreeMap<String, MigrationId>,
    references: BTreeMap<String, BTreeSet<MigrationId>>,
    programs: BTreeMap<(String, u32), MigrationId>,
}

impl Frontier {
    pub(super) fn required(
        &self,
        file: &File,
        program: Option<&DataMigration>,
    ) -> BTreeSet<MigrationId> {
        let mut required = BTreeSet::new();
        required.extend(
            file.touches()
                .filter_map(|model| self.models.get(model))
                .cloned(),
        );
        let names = file.after.models.values().map(|table| &table.name);
        required.extend(
            file.references()
                .chain(names)
                .filter_map(|table| self.tables.get(table))
                .cloned(),
        );
        for name in file.removed() {
            if let Some(readers) = self.references.get(name) {
                required.extend(readers.iter().cloned());
            }
        }
        if let Some(program) = program {
            required.extend(
                program
                    .requires
                    .iter()
                    .filter_map(|step| self.programs.get(step))
                    .cloned(),
            );
        }
        required
    }

    pub(super) fn record(&mut self, file: &File) -> Result<()> {
        for label in file.touches() {
            self.models.insert(label.clone(), file.id.clone());
        }
        for name in file.references() {
            self.references
                .entry(name.clone())
                .or_default()
                .insert(file.id.clone());
        }
        for name in file.removed() {
            self.tables.insert(name.clone(), file.id.clone());
            self.references.remove(name);
        }
        for table in file.after.models.values() {
            if !file
                .before
                .models
                .values()
                .any(|old| old.name == table.name)
            {
                self.tables.insert(table.name.clone(), file.id.clone());
            }
        }
        for (module, definition) in &file.after.modules {
            if !file.before.modules.contains_key(module) {
                for sql in definition.ddl(module, crate::db::Dialect::Sqlite)? {
                    if let (table, true) = module_object(&sql)? {
                        self.tables.insert(table.into(), file.id.clone());
                    }
                }
            }
        }
        if let [Change::Data { name, version, .. }] = file.operations.as_slice() {
            self.programs
                .insert((name.clone(), *version), file.id.clone());
        }
        Ok(())
    }
}

impl Source {
    pub(super) fn compile(
        &self,
        history: &mut History,
        program: &dyn Fn(&History, &File) -> Result<DataMigration>,
    ) -> Result<()> {
        let mut frontier = Frontier::default();
        for id in &self.order {
            let stored = &self.files[id];
            let file = &stored.file;
            let callback = match file.operations.first() {
                Some(Change::Data { .. }) => Some(program(history, file)?),
                _ => None,
            };
            let required = frontier.required(file, callback.as_ref());
            let direct: BTreeSet<_> = file.dependencies.iter().map(|d| d.id.clone()).collect();
            if !required.is_subset(&direct)
                && let Some(missing) = required.difference(&self.ancestors(id)).next()
            {
                return Err(Error::Schema(format!(
                    "{id} needs dependency {missing}. Resolve conflicting edits before joining branches"
                )));
            }
            let entry = file.replay(history, callback)?;
            frontier.record(file)?;
            history.latest = entry.after.clone();
            history.entries.push((entry, stored.checksum.clone()));
        }
        Ok(())
    }
}
