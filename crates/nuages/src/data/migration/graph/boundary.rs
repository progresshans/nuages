//! A stable source for offline inspection and deployment. No database's
//! installation positions are needed to identify an app frontier.
use super::{BTreeMap, BTreeSet, Error, History, MigrationId, Result, Schema, Source};
use std::str::FromStr;

/// A numbered prefix or a set of app migrations with all of their parents.
/// Parse `"library.books,staff.notices"` or pass an array of [MigrationId]s.
/// A number cannot refer to an installation-dependent position in an app graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationPoint {
    Number(usize),
    Apps(Vec<MigrationId>),
}

impl From<usize> for MigrationPoint {
    fn from(n: usize) -> Self {
        Self::Number(n)
    }
}

impl From<MigrationId> for MigrationPoint {
    fn from(id: MigrationId) -> Self {
        Self::Apps(vec![id])
    }
}

impl<const N: usize> From<[MigrationId; N]> for MigrationPoint {
    fn from(ids: [MigrationId; N]) -> Self {
        Self::Apps(ids.into())
    }
}

impl FromStr for MigrationPoint {
    type Err = Error;

    fn from_str(input: &str) -> Result<Self> {
        if let Ok(n) = input.parse() {
            Ok(Self::Number(n))
        } else {
            Ok(Self::Apps(
                input.split(',').map(str::parse).collect::<Result<_>>()?,
            ))
        }
    }
}

// The manifest and execution sources are already topologically sorted. Walk
// them in opposite directions to find dependents or prerequisites. Preserve
// the original ordering when consuming this set, including independent apps.
pub(super) fn closure<'a, D: Iterator<Item = &'a MigrationId>>(
    nodes: impl DoubleEndedIterator<Item = (&'a MigrationId, D)>,
    mut selected: BTreeSet<MigrationId>,
    reverse: bool,
) -> BTreeSet<MigrationId> {
    if reverse {
        for (id, mut parents) in nodes {
            if parents.any(|p| selected.contains(p)) {
                selected.insert(id.clone());
            }
        }
    } else {
        for (id, parents) in nodes.rev() {
            if selected.contains(id) {
                selected.extend(parents.cloned());
            }
        }
    }
    selected
}

impl Source {
    pub(super) fn select(
        &self,
        seeds: BTreeSet<MigrationId>,
        reverse: bool,
    ) -> BTreeSet<MigrationId> {
        closure(
            self.order.iter().map(|id| {
                let parents = &self.files[id].file.dependencies;
                (id, parents.iter().map(|parent| &parent.id))
            }),
            seeds,
            reverse,
        )
    }

    // Move an entire closed subgraph to the front, before replay. This is
    // still a valid topological order even if a new unrelated app sorts
    // before the first installed migration. Never relabel journal entries.
    pub(super) fn arrange(&mut self, point: &MigrationPoint) -> Result<usize> {
        let ids = match point {
            MigrationPoint::Number(n) if *n <= self.base => return Ok(*n),
            MigrationPoint::Number(_) => {
                return Err(Error::Schema(format!(
                    "numbered migrations end at {}. Use app.name for app history",
                    self.base
                )));
            }
            MigrationPoint::Apps(ids) => ids,
        };
        if ids.is_empty() {
            return Err(Error::Invalid("expected at least one app migration"));
        }
        let mut seeds = BTreeSet::new();
        for id in ids {
            id.validate()?;
            if !self.files.contains_key(id) {
                return Err(Error::Schema(format!("unknown app migration {id}")));
            }
            if !seeds.insert(id.clone()) {
                return Err(Error::Schema(format!("repeated app migration {id}")));
            }
        }
        let selected = self.select(seeds, false);
        self.order.sort_by_key(|id| !selected.contains(id));
        Ok(self.base + selected.len())
    }
}

impl History {
    pub(in crate::data::migration) fn app_id(&self, position: usize) -> Option<&MigrationId> {
        let graph = self.graph.as_ref()?;
        graph.order.get(position.checked_sub(graph.base + 1)?)
    }

    /// Anchor the entire graph window rather than one last file. Unlike a
    /// numbered history, an independent app need not be a parent of the tip.
    pub(in crate::data::migration) fn window_checksum(
        &self,
        from: usize,
        through: usize,
    ) -> Option<String> {
        use sha2::{Digest, Sha256};
        if through == 0 {
            return None;
        }
        if self.app_id(through).is_none() {
            return Some(self.entries[through - 1].1.clone());
        }
        let mut digest = Sha256::new();
        digest.update(format!("nuages-window-v1\n{from}\n{through}\n"));
        for (_, checksum) in &self.entries[..through] {
            digest.update(checksum.as_bytes());
        }
        Some(hex::encode(digest.finalize()))
    }
}

// A named squash binds the selected dependency closure, even when an
// independent application subsequently sorts ahead of the installed one.
impl Source {
    pub(in crate::data::migration) fn covered(&self, through: usize) -> &[MigrationId] {
        &self.order[..through.saturating_sub(self.base)]
    }

    /// Replay only the included sparse deltas. Another branch's table may
    /// occur anywhere in the current full snapshots and must not leak into
    /// the compact CREATE statements. Never evaluate a data program here.
    pub(in crate::data::migration) fn checkpoint(
        &self,
        through: usize,
        apps: &[MigrationId],
        history: &History,
    ) -> Result<(Vec<usize>, Schema)> {
        if self.base + apps.len() != through {
            return Err(Error::Schema(
                "squash coverage does not match its endpoint".into(),
            ));
        }
        let mut schema = self
            .base
            .checked_sub(1)
            .map(|index| history.entries[index].0.after.clone())
            .unwrap_or_default();
        let positions: BTreeMap<_, _> = self
            .order
            .iter()
            .enumerate()
            .map(|(i, id)| (id, self.base + i))
            .collect();
        let mut indexes: Vec<usize> = (0..self.base).collect();
        let mut included = BTreeSet::new();
        for id in apps {
            id.validate()?;
            let &index = positions
                .get(id)
                .ok_or_else(|| Error::Schema(format!("missing app migration {id} in squash")))?;
            let file = &self.files[id].file;
            if file
                .dependencies
                .iter()
                .any(|dep| !included.contains(&dep.id))
                || !included.insert(id)
            {
                return Err(Error::Schema(format!(
                    "invalid dependency order at {id} in squash"
                )));
            }
            file.apply_delta(&mut schema)?;
            indexes.push(index);
        }
        schema.catalog()?;
        Ok((indexes, schema))
    }

    /// Materialize virtual forward rows to reuse the normal active-set and
    /// dependency checks. They are never sent to a database. The compact
    /// entry itself remains the only item in the execution plan.
    pub(in crate::data::migration) fn install_checkpoint(
        &mut self,
        through: usize,
        apps: &[MigrationId],
        rows: &mut Vec<(i64, String)>,
    ) {
        self.compact_end = through;
        let skip = usize::from(!rows.is_empty());
        rows.splice(
            ..skip,
            apps.iter().enumerate().map(|(index, id)| {
                (
                    (self.base + index + 1) as i64,
                    self.files[id].checksum.clone(),
                )
            }),
        );
    }
}
