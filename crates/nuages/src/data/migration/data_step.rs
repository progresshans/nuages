//! A versioned, application-owned data change. Files describe a registered
//! program and its inputs. They never contain executable code or arbitrary SQL.
use super::historical::Conversion;
use super::{Change, Historical, History, Migration, MigrationPreview, Migrations, Schema};
use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, future::Future, path::PathBuf, pin::Pin};

/// A data migration borrows the runner's transaction for one invocation.
/// Use a noncapturing closure such as `|db| Box::pin(move_rows(db))`.
pub type DataStep =
    for<'a> fn(Historical<'a>) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

/// Trusted maintenance code, separate from HTTP policies and model hooks.
/// The migration key and version are immutable once committed. Keep every
/// handler needed by history available, including on a new installation.
#[derive(Clone)]
pub struct DataMigration {
    name: String,
    version: u32,
    pub(super) models: Vec<String>,
    source_hash: Option<String>,
    forward: Program,
    backward: Option<DataStep>,
    pub(super) skip_empty: bool,
    pub(super) requires: BTreeSet<(String, u32)>,
}

#[derive(Clone)]
enum Program {
    Handler(DataStep),
    Inverse(DataStep),
    Convert(Conversion),
}

impl DataMigration {
    /// Register the exact names of models allowed in the historical snapshot.
    /// Record the migration with [Migrations::make_data] after its schema file.
    pub fn new(name: &str, version: u32, models: &[&str], forward: DataStep) -> Self {
        let mut models: Vec<_> = models.iter().map(|s| s.to_string()).collect();
        models.sort();
        Self {
            name: name.to_owned(),
            version,
            models,
            source_hash: None,
            forward: Program::Handler(forward),
            skip_empty: false,
            requires: BTreeSet::new(),
            backward: None,
        }
    }

    /// Convert a stored scalar to a separate nullable column in the same
    /// historical model. Keep writers stopped. The source is never removed.
    /// Matching values are left alone and conflicting values abort the step.
    ///
    /// Text uses the model parsers and formatters. Integers and decimals
    /// convert by numerical value, rejecting rounding, range errors and NULL
    /// replacement. WideDecimal moves between native and portable storage
    /// at the same precision and scale. Date and timestamp conversions require UTC midnight.
    /// Use a separate schema step to require values after the conversion.
    ///
    /// The database plan checks the first pending conversion without writing.
    /// Application callbacks do not run during planning. As with [Self::new],
    /// provide [Self::reverse] explicitly if the operation is reversible.
    pub fn convert(name: &str, version: u32, model: &str, from: &str, to: &str) -> Self {
        Self {
            name: name.to_owned(),
            version,
            models: vec![model.to_owned()],
            source_hash: None,
            skip_empty: true,
            requires: BTreeSet::new(),
            forward: Program::Convert(Conversion {
                from: from.to_owned(),
                to: to.to_owned(),
            }),
            backward: None,
        }
    }

    /// Require an earlier registered data step, including one owned by
    /// another app. The name and exact version must already occur in the
    /// verified prefix. This never inserts steps or rewrites old checksums.
    pub fn requires(mut self, name: &str, version: u32) -> Self {
        self.requires.insert((name.to_owned(), version));
        self
    }

    fn check_predecessors(&self, history: &History) -> Result<()> {
        for (name, version) in &self.requires {
            if !history.contains_program(name, *version) {
                return Err(Error::Schema(format!(
                    "data migration {} v{} requires {name} v{version} earlier in history. Record the prerequisite first",
                    self.name, self.version
                )));
            }
        }
        Ok(())
    }

    /// Pin a self-contained migration source file in addition to its version.
    /// Only its digest is written. Include any helper behavior in the version.
    pub fn source(mut self, source: &str) -> Self {
        self.source_hash = Some(hex::encode(Sha256::digest(source.replace("\r\n", "\n"))));
        self
    }

    /// Certify that this callback only transforms existing rows. A reviewed
    /// squashed installation may skip it on an empty database. Never mark a
    /// seed or a callback with other effects. Ordinary installs and upgrades
    /// still run it. This does not change the original v7 file or its checksum.
    pub fn skip_on_empty(mut self) -> Self {
        self.skip_empty = true;
        self
    }

    /// Supply the inverse explicitly. Without it, automatic revert is refused.
    pub fn reverse(mut self, step: DataStep) -> Self {
        self.backward = Some(step);
        self
    }

    pub(super) fn reversible(&self) -> bool {
        self.backward.is_some()
    }

    // A named undo is a new, forward journal event. Bind the reviewed
    // reverse callback and never execute an automatic conversion backwards.
    pub(super) fn inverse_binding(&self) -> Result<Self> {
        Ok(Self {
            forward: Program::Inverse(self.backward.ok_or(Error::Internal)?),
            backward: None,
            ..self.clone()
        })
    }

    pub(super) fn operation(&self) -> Change {
        Change::Data {
            name: self.name.clone(),
            version: self.version,
            models: self.models.clone(),
            conversion: match &self.forward {
                Program::Handler(_) | Program::Inverse(_) => None,
                Program::Convert(columns) => Some(columns.clone()),
            },
            source_hash: self.source_hash.clone(),
            reversible: self.reversible(),
        }
    }

    pub(super) fn preview(&self, reverse: bool) -> String {
        let mut prefix = String::new();
        for (name, version) in &self.requires {
            prefix.push_str(&format!(
                "-- Requires earlier data migration {name} v{version}.\n"
            ));
        }
        if !reverse && let Program::Convert(pair) = &self.forward {
            return format!(
                "{prefix}-- Convert {} v{} on {} from {} to {} without replacing existing values. Stop writers first.\n",
                self.name, self.version, self.models[0], pair.from, pair.to
            );
        }
        let action = if reverse || matches!(self.forward, Program::Inverse(_)) {
            "Reverse"
        } else {
            "Run"
        };
        format!(
            "{prefix}-- {action} data migration {} v{} using historical models {}. Stop writers first.\n",
            self.name,
            self.version,
            self.models.join(", ")
        )
    }

    pub(super) async fn check_rows(&self, mut db: Historical<'_>) -> Result<()> {
        if let Program::Convert(pair) = &self.forward {
            pair.scan(&mut db, &self.models[0], false).await?;
        }
        Ok(())
    }

    pub(super) async fn run(&self, mut db: Historical<'_>, reverse: bool) -> Result<()> {
        if reverse {
            let step = self.backward.ok_or_else(|| {
                Error::Schema(format!(
                    "data migration {} v{} is irreversible",
                    self.name, self.version
                ))
            })?;
            return step(db).await;
        }
        match &self.forward {
            Program::Handler(step) | Program::Inverse(step) => step(db).await,
            Program::Convert(pair) => pair.scan(&mut db, &self.models[0], true).await,
        }
    }

    fn check_inputs(&self, schema: &Schema) -> Result<()> {
        for model in &self.models {
            if !schema.models.contains_key(model) {
                return Err(Error::Schema(format!(
                    "data migration {} v{} needs historical model {model}",
                    self.name, self.version
                )));
            }
        }
        if let Program::Convert(pair) = &self.forward {
            pair.validate(&schema.models[&self.models[0]])?;
        }
        Ok(())
    }
}

impl Migrations {
    /// Make an operation available to the migration runner. Registration
    /// alone does not author a file or execute the operation.
    pub fn data_migration(mut self, migration: DataMigration) -> Self {
        self.programs.push(migration);
        self
    }

    pub(super) fn validate_programs(&self) -> Result<()> {
        let mut keys = BTreeSet::new();
        for program in &self.programs {
            let name = &program.name;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
                || name.starts_with('-')
                || program.version == 0
                || program.models.is_empty()
                || program
                    .models
                    .iter()
                    .any(|m| m.is_empty() || m.chars().any(char::is_control))
                || program.models.windows(2).any(|p| p[0] == p[1])
            {
                return Err(Error::Schema("a data migration needs a stable name, positive version and distinct model names".into()));
            }
            if !keys.insert((name, program.version)) {
                return Err(Error::Schema(format!(
                    "duplicate data migration {name} v{}",
                    program.version
                )));
            }
        }
        // Declarations may be registered in any order. Diagnose invalid
        // graphs even when neither endpoint has a history file yet.
        for program in &self.programs {
            for (name, version) in &program.requires {
                if !keys.contains(&(name, *version)) {
                    return Err(Error::Schema(format!(
                        "data migration {} v{} requires unregistered {name} v{version}",
                        program.name, program.version
                    )));
                }
            }
        }
        let mut pending = self
            .programs
            .iter()
            .filter(|p| !p.requires.is_empty())
            .collect::<Vec<_>>();
        let mut resolved = self
            .programs
            .iter()
            .filter(|p| p.requires.is_empty())
            .map(|p| (&p.name, p.version))
            .collect::<BTreeSet<_>>();
        while !pending.is_empty() {
            let previous = pending.len();
            pending.retain(|p| {
                if p.requires
                    .iter()
                    .all(|(name, v)| resolved.contains(&(name, *v)))
                {
                    resolved.insert((&p.name, p.version));
                    false
                } else {
                    true
                }
            });
            if pending.len() == previous {
                let names = pending
                    .iter()
                    .map(|p| format!("{} v{}", p.name, p.version))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Error::Schema(format!(
                    "data migration dependency cycle blocks {names}"
                )));
            }
        }
        Ok(())
    }

    pub(super) fn program(&self, name: &str, version: u32) -> Result<&DataMigration> {
        self.programs.iter().find(|m| m.name == name && m.version == version)
            .ok_or_else(|| Error::Schema(format!("register the original data migration {name} v{version} before reading this history")))
    }

    pub(super) fn resolve_program(
        &self,
        history: &History,
        operations: &[Change],
    ) -> Result<DataMigration> {
        let [op @ Change::Data { name, version, .. }] = operations else {
            return Err(Error::Schema(
                "expected one registered data migration in a v7 file".into(),
            ));
        };
        let program = self.program(name, *version)?;
        program.check_predecessors(history)?;
        program.check_inputs(&history.latest)?;
        if program.operation() != *op || history.contains_program(name, *version) {
            return Err(Error::Schema(format!(
                "data migration {name} v{version} changed or occurs twice. Keep the original registration and use a new version for new work"
            )));
        }
        Ok(program.clone())
    }

    fn draft_data(&self, name: &str, version: u32) -> Result<Option<Migration>> {
        let history = self.ready()?;
        history.numbered_only()?;
        let program = self.program(name, version)?;
        if history.contains_program(name, version) {
            return Ok(None);
        }
        program.check_predecessors(&history)?;
        program.check_inputs(&history.latest)?;
        Ok(Some(Migration {
            version: 7,
            id: history.entries.len() + 1,
            parent: history.previous(),
            before: history.latest.clone(),
            after: history.latest,
            operations: vec![program.operation()],
            statements: vec![],
            #[cfg(feature = "sqlite")]
            script: vec![],
            reversible: program.reversible(),
            program: Some(program.clone()),
        }))
    }

    /// Preview one registered data change offline. Never calls its handler.
    pub fn preview_data(&self, name: &str, version: u32) -> Result<Option<MigrationPreview>> {
        self.draft_data(name, version)?
            .as_ref()
            .map(Migration::as_preview)
            .transpose()
    }

    /// Write one data-only file once its required schema has been recorded.
    /// Repeating this request for the same name and version returns None.
    pub fn make_data(&self, name: &str, version: u32) -> Result<Option<PathBuf>> {
        self.draft_data(name, version)?
            .map(|file| self.append(&file))
            .transpose()
    }
}

impl History {
    fn contains_program(&self, name: &str, version: u32) -> bool {
        self.entries.iter().any(|(m, _)| {
            m.program
                .as_ref()
                .is_some_and(|p| p.name == name && p.version == version)
        })
    }
}
