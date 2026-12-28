//! Reconstruct each installation from immutable app events. An explicit
//! unapply appends the inverse of an active event. Removing an unrelated
//! later row would invalidate its DDL and catalog evidence.
use super::{BTreeMap, BTreeSet, Error, History, MigrationId, Migrations, Result, Source};
use sha2::{Digest, Sha256};
use std::fmt;

#[derive(Clone)]
pub(in crate::data::migration) struct NamedTarget {
    id: MigrationId,
    undo: bool,
}

#[derive(Clone)]
pub(in crate::data::migration) struct Event {
    pub(in crate::data::migration) id: MigrationId,
    pub(in crate::data::migration) undo_of: Option<usize>,
    undone_by: Option<usize>,
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    pub(in crate::data::migration) selected: bool,
}

impl Event {
    pub(in crate::data::migration) fn status(&self, last_applied: usize) -> &'static str {
        if self.undone_by.is_some_and(|id| id <= last_applied) {
            "unapplied"
        } else {
            "applied"
        }
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.undo_of {
            Some(position) => write!(f, "unapply {} from {position:06}", self.id),
            None => fmt::Display::fmt(&self.id, f),
        }
    }
}

impl Migrations {
    pub(crate) fn named_target(&self, app: &str, name: &str, undo: bool) -> Result<(Self, bool)> {
        let id = MigrationId::new(app, name);
        id.validate()?;
        let mut selected = self.clone();
        selected.app_target = Some(NamedTarget {
            id: id.clone(),
            undo,
        });
        let history = selected.history()?;
        let graph = history.graph.ok_or(Error::Internal)?;
        let latest = !undo && graph.ancestors(&id).len() + 1 == graph.order.len();
        Ok((selected, latest))
    }

    /// Named inverses run as forward, journaled events. The ordinary
    /// numbered revert still removes the end of a reversible prefix.
    pub(crate) fn app_unapply(&self) -> bool {
        self.app_target.as_ref().is_some_and(|request| request.undo)
    }
}

fn inverse_checksum(position: usize, source: &str) -> String {
    let bytes = format!("nuages-app-unapply-v1\n{position}\n{source}\n");
    hex::encode(Sha256::digest(bytes.as_bytes()))
}

impl Source {
    pub(super) fn require_target(&self, target: &NamedTarget) -> Result<()> {
        if self.files.contains_key(&target.id) {
            Ok(())
        } else {
            Err(Error::Schema(format!(
                "unknown app migration {}",
                target.id
            )))
        }
    }

    pub(in crate::data::migration) fn event(&self, position: usize) -> Option<&Event> {
        self.events.get(position.checked_sub(self.base + 1)?)
    }

    fn selection(&self) -> BTreeSet<MigrationId> {
        let Some(request) = &self.request else {
            return BTreeSet::new();
        };
        let mut selected = BTreeSet::from([request.id.clone()]);
        if request.undo {
            for id in &self.order {
                if self.files[id]
                    .file
                    .dependencies
                    .iter()
                    .any(|p| selected.contains(&p.id))
                {
                    selected.insert(id.clone());
                }
            }
        } else {
            selected.extend(self.ancestors(&request.id));
        }
        selected
    }

    /// Fold the exact installed prefix, including an interrupted MySQL row.
    /// Each inverse hash binds both the original bytes and the position of
    /// that particular application, so it cannot undo a later reapplication.
    fn schedule(&mut self, rows: Vec<(i64, String)>) -> Result<Option<usize>> {
        let files: BTreeMap<_, _> = self.files.iter().map(|(id, f)| (&f.checksum, id)).collect();
        let mut active: BTreeMap<MigrationId, usize> = BTreeMap::new();
        let mut inverses: BTreeMap<String, MigrationId> = BTreeMap::new();
        let selected = self.selection();
        let event = |id: &MigrationId, undo_of: Option<usize>| Event {
            id: id.clone(),
            undo_of,
            undone_by: None,
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            selected: self.request.as_ref().map_or(undo_of.is_none(), |request| {
                request.undo == undo_of.is_some() && selected.contains(id)
            }),
        };
        let mut events = Vec::new();
        let mut prefix = 0;
        for (position, checksum) in rows {
            if position <= self.base as i64 {
                prefix = usize::try_from(position)
                    .map_err(|_| Error::Schema("invalid migration ID".into()))?;
                continue;
            }
            let index = self.base + events.len() + 1;
            if position != index as i64 {
                return Err(Error::Schema(format!(
                    "invalid app migration position {position}"
                )));
            }
            if let Some(id) = files.get(&checksum).copied() {
                if active.insert(id.clone(), index).is_some() {
                    return Err(Error::Schema(format!(
                        "duplicate active app migration {id}"
                    )));
                }
                for parent in &self.files[id].file.dependencies {
                    if !active.contains_key(&parent.id) {
                        return Err(Error::Schema(format!(
                            "installed app migration {id} precedes its prerequisite {}",
                            parent.id
                        )));
                    }
                }
                inverses.insert(inverse_checksum(index, &checksum), id.clone());
                events.push(event(id, None));
            } else if let Some(id) = inverses.remove(&checksum) {
                let original = active.remove(&id).ok_or(Error::Internal)?;
                if let Some(child) = active.keys().find(|key| {
                    self.files[*key]
                        .file
                        .dependencies
                        .iter()
                        .any(|p| p.id == id)
                }) {
                    return Err(Error::Schema(format!(
                        "cannot unapply {id} before its installed dependent {child}"
                    )));
                }
                events[original - self.base - 1].undone_by = Some(index);
                events.push(event(&id, Some(original)));
            } else {
                return Err(Error::Schema(format!(
                    "migration {position} has an unknown app checksum. Restore the exact deployed files"
                )));
            }
        }
        let mut stop = None;
        if let Some(target) = &self.request {
            if target.undo {
                // Work backwards through actual installation positions, not
                // the order a new installation happens to use today.
                let mut remove: Vec<_> = active
                    .iter()
                    .filter(|(id, _)| selected.contains(*id))
                    .map(|(id, position)| (*position, id.clone()))
                    .collect();
                remove.sort_unstable();
                for (position, id) in remove.into_iter().rev() {
                    events.push(event(&id, Some(position)));
                    active.remove(&id);
                }
                // A no-op unapply must not install a missing numbered prefix.
                stop = Some(if events.is_empty() {
                    prefix
                } else {
                    self.base + events.len()
                });
            } else {
                for id in &self.order {
                    if selected.contains(id) && !active.contains_key(id) {
                        active.insert(id.clone(), self.base + events.len() + 1);
                        events.push(event(id, None));
                    }
                }
                stop = Some(self.base + events.len());
            }
        }
        // Keep every remaining forward step available to ordinary startup,
        // catalog inspection and a later apply, beyond any selected stop.
        for id in &self.order {
            if !active.contains_key(id) {
                events.push(event(id, None));
            }
        }
        self.events = events;
        Ok(stop)
    }
}

impl History {
    /// The ordinary compiler verified every file and historical binding
    /// before DB inspection. Reuse these bindings when installation order
    /// differs, without reading files or invoking data handlers again.
    pub(in crate::data::migration) fn bind_apps(
        mut self,
        rows: Vec<(i64, String)>,
    ) -> Result<Self> {
        let Some(mut source) = self.graph.take() else {
            return Ok(self);
        };
        if let Some(stop) = source.schedule(rows)? {
            self.target = Some(stop);
        }
        if source.events.len() != source.order.len()
            || source
                .events
                .iter()
                .zip(&source.order)
                .any(|(e, id)| e.undo_of.is_some() || &e.id != id)
        {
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
            for event in &source.events {
                let stored = &source.files[&event.id];
                let (entry, checksum) = match event.undo_of {
                    Some(position) => (
                        stored.file.inverse(&self, position)?,
                        inverse_checksum(position, &stored.checksum),
                    ),
                    None => (
                        stored
                            .file
                            .replay(&self, programs.get(&event.id).cloned())?,
                        stored.checksum.clone(),
                    ),
                };
                self.latest = entry.after.clone();
                self.entries.push((entry, checksum));
            }
        }
        self.graph = Some(source);
        Ok(self)
    }
}
