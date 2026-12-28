//! Files are immutable app-local deltas. Only the runtime assigns numeric
//! journal positions, preserving every database's already installed order.
mod author;
mod compile;
mod journal;
pub(super) use journal::{Event, NamedTarget};
mod order;
#[cfg(test)]
pub(super) mod tests;

use super::{
    BranchPoint, Change, Error, History, Migration, MigrationChange, Migrations, Previous, Result,
    Schema, Upgrade,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
    str::FromStr,
};

/// An app-local migration identity, independent of its installation position.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationId {
    pub app: String,
    pub name: String,
}

impl MigrationId {
    fn new(app: &str, name: &str) -> Self {
        Self {
            app: app.into(),
            name: name.into(),
        }
    }

    fn validate(&self) -> Result<()> {
        let valid =
            |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if !valid(&self.app) || !valid(&self.name) {
            return Err(Error::Invalid(
                "expected app.name with ASCII letters, digits or underscores in each part",
            ));
        }
        Ok(())
    }

    fn relative(&self) -> PathBuf {
        PathBuf::from("apps")
            .join(&self.app)
            .join(format!("{}.json", self.name))
    }
}

impl fmt::Display for MigrationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.app, self.name)
    }
}

impl FromStr for MigrationId {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self> {
        let (app, name) = value
            .split_once('.')
            .ok_or(Error::Invalid("expected app.name"))?;
        let id = Self::new(app, name);
        id.validate()?;
        Ok(id)
    }
}

/// A migration to author. The model label before the first dot owns its
/// storage. Framework modules belong to the `nuages` app. The current app
/// head and required table creators are added automatically.
pub struct AppMigration {
    id: MigrationId,
    dependencies: BTreeSet<MigrationId>,
    upgrades: Vec<Upgrade>,
    data: Option<(String, u32)>,
    join: bool,
}

impl AppMigration {
    pub fn new(app: &str, name: &str) -> Self {
        Self {
            id: MigrationId::new(app, name),
            dependencies: BTreeSet::new(),
            upgrades: Vec::new(),
            data: None,
            join: false,
        }
    }

    /// Also require a recorded migration, e.g. a seed from another app.
    pub fn depends_on(mut self, app: &str, name: &str) -> Self {
        self.dependencies.insert(MigrationId::new(app, name));
        self
    }

    /// Add an explicit storage decision. Use the same operations as
    /// [Migrations::make_with] within this app's ownership boundary.
    pub fn upgrade(mut self, upgrade: Upgrade) -> Self {
        self.upgrades.push(upgrade);
        self
    }

    /// Record one registered historical data program instead of schema edits.
    pub fn data(mut self, name: &str, version: u32) -> Self {
        self.data = Some((name.into(), version));
        self
    }

    /// Join independent branches of the same app without changing data.
    pub fn join(mut self) -> Self {
        self.join = true;
        self
    }
}

#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct MigrationNode {
    pub id: MigrationId,
    pub checksum: String,
    pub dependencies: Vec<MigrationId>,
    pub reversible: bool,
    /// Empty only for an explicit branch join.
    pub changes: Vec<MigrationChange>,
}

/// Offline review in deterministic dependency order. The prefix is the
/// last numbered migration, if any. Nodes never include literal fill values.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct MigrationGraph {
    pub prefix: Option<BranchPoint>,
    pub nodes: Vec<MigrationNode>,
    /// Multiple local heads require an explicit join before applying.
    pub heads: BTreeMap<String, Vec<String>>,
}

impl MigrationGraph {
    /// Include the named node and all prerequisites, in application order.
    /// With `reverse`, show it and all dependents, consumers first. This
    /// describes dependencies only. It does not inspect installed state.
    pub fn plan(&self, app: &str, name: &str, reverse: bool) -> Result<Vec<&MigrationNode>> {
        let target = MigrationId::new(app, name);
        let mut included = BTreeSet::new();
        // The manifest is already topologically sorted.
        if reverse {
            for node in &self.nodes {
                if node.id == target || node.dependencies.iter().any(|d| included.contains(d)) {
                    included.insert(&node.id);
                }
            }
        } else {
            for node in self.nodes.iter().rev() {
                if node.id == target || included.contains(&node.id) {
                    included.insert(&node.id);
                    included.extend(&node.dependencies);
                }
            }
        }
        if !included.contains(&target) {
            return Err(Error::Schema(format!("unknown app migration {target}")));
        }
        let mut plan: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| included.contains(&n.id))
            .collect();
        if reverse {
            plan.reverse();
        }
        Ok(plan)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    id: MigrationId,
    checksum: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: u32,
    id: MigrationId,
    prefix: Option<Previous>,
    dependencies: Vec<Dependency>,
    // Sparse snapshots. Unrelated apps do not enter this file's identity.
    before: Schema,
    after: Schema,
    operations: Vec<Change>,
    join: bool,
}

struct Stored {
    file: File,
    checksum: String,
}

impl Stored {
    fn preview(&self, entry: &Migration) -> Result<MigrationNode> {
        Ok(MigrationNode {
            id: self.file.id.clone(),
            checksum: self.checksum.clone(),
            dependencies: self
                .file
                .dependencies
                .iter()
                .map(|d| d.id.clone())
                .collect(),
            reversible: entry.reversible,
            changes: entry.as_preview()?.changes,
        })
    }
}

#[derive(Default)]
pub(super) struct Source {
    pub(super) base: usize,
    files: BTreeMap<MigrationId, Stored>,
    order: Vec<MigrationId>,
    request: Option<NamedTarget>,
    events: Vec<Event>,
}

impl Migrations {
    /// Check both the numbered prefix and the app graph. Independent heads
    /// are visible here even when normal commands need a join first.
    pub fn graph(&self) -> Result<MigrationGraph> {
        let history = self.graph_history(false)?;
        let mut nodes = Vec::new();
        let mut heads = BTreeMap::new();
        let mut prefix = history.entries.len();
        if let Some(source) = &history.graph {
            prefix = source.base;
            heads = source.heads();
            for (id, (entry, _)) in source.order.iter().zip(&history.entries[prefix..]) {
                nodes.push(source.files[id].preview(entry)?);
            }
        }
        Ok(MigrationGraph {
            prefix: prefix.checked_sub(1).map(|i| BranchPoint {
                id: prefix,
                checksum: history.entries[i].1.clone(),
            }),
            nodes,
            heads,
        })
    }

    pub(super) fn history(&self) -> Result<History> {
        self.graph_history(true)
    }

    fn graph_history(&self, require_join: bool) -> Result<History> {
        let mut history = self.numbered()?;
        let mut source = Source::read(&self.path, &history)?;
        if let Some(target) = &self.app_target {
            source.require_target(target)?;
            source.request = Some(target.clone());
        }
        if !source.files.is_empty() {
            if require_join {
                source.require_joined()?;
            }
            source.compile(&mut history, &|h, f| self.resolve_program(h, &f.operations))?;
            history.graph = Some(Box::new(source));
        }
        Ok(history)
    }
}

impl History {
    pub(super) fn numbered_only(&self) -> Result<()> {
        if self.graph.is_some() {
            return Err(Error::Schema(
                "the numbered prefix is frozen. Use migrations graph and migrations make --app APP --name NAME for app history".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn numbered_target(&self, target: usize) -> Result<()> {
        if self.graph.as_ref().is_some_and(|g| target > g.base) {
            return Err(Error::Schema(
                "app journal positions depend on installed history. Use app.name instead of a number".into(),
            ));
        }
        Ok(())
    }
}
