//! Keep the model-to-report mapping with the app's existing storage registry.
//! It must never register a model or grant direct storage access.
use super::{App, DigestKey, Error, Result, hash};
use crate::{
    ObjectId,
    data::{Model, Transaction},
    db::{self, Conn, Dialect, Tx},
};
use std::{
    any::TypeId,
    collections::{BTreeSet, HashMap},
};

type Scope = (&'static str, ObjectId);

#[derive(Default)]
pub(crate) struct Dependencies {
    groups: HashMap<TypeId, BTreeSet<&'static str>>,
    scoped: BTreeSet<&'static str>,
}

impl App {
    /// Invalidate a named shared report group when a resource or an authorized
    /// transaction writes M. Register M and configure [App::cache] separately.
    /// Scoped writes invalidate the current organization only. Register all
    /// source models explicitly, including parents of cascading changes.
    pub fn invalidate_cache_on<M: Model>(mut self, group: &'static str) -> Self {
        let deps = &mut self.registry.access.cache;
        deps.groups
            .entry(TypeId::of::<M>())
            .or_default()
            .insert(group);
        if M::SCOPE.is_some() {
            deps.scoped.insert(group);
        }
        self
    }
}

impl Dependencies {
    pub(crate) fn validate(
        &self,
        enabled: bool,
        registered: impl Fn(TypeId) -> bool,
    ) -> Result<()> {
        for (model, groups) in &self.groups {
            if !enabled {
                return Err(Error::Schema(
                    "cache invalidation requires App::cache".into(),
                ));
            }
            if !registered(*model) {
                return Err(Error::Schema(format!(
                    "unregistered cache dependency for {groups:?}"
                )));
            }
            if groups.iter().any(|g| g.trim().is_empty()) {
                return Err(Error::Invalid("cache resource"));
            }
        }
        Ok(())
    }

    pub(super) fn scoped_key(
        &self,
        group: &str,
        scope: Option<Scope>,
    ) -> Result<Option<DigestKey>> {
        scope
            .filter(|_| self.scoped.contains(group))
            .map(|org| hash(&(group, org)))
            .transpose()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Invalidation {
    group: &'static str,
    scope: Option<Scope>,
}

impl Transaction {
    pub(crate) fn cache_changed<M: Model>(&mut self) {
        let Some(groups) = self.storage.cache.groups.get(&TypeId::of::<M>()) else {
            return;
        };
        let scope = if M::SCOPE.is_some() {
            let Some(org) = self.organization() else {
                return;
            };
            Some(org)
        } else {
            None
        };
        for &group in groups {
            let change = Invalidation { group, scope };
            // Append only the first occurrence. A rolled-back savepoint can
            // truncate the suffix without losing an earlier outer write.
            if !self.cache_changes.contains(&change) {
                self.cache_changes.push(change);
            }
        }
    }
}

// The generation update and the original business write commit together.
// Acquire generation rows in a stable order even for multi-model commands.
pub(crate) async fn flush(mut tx: Tx, mut changes: Vec<Invalidation>) -> Result<Tx> {
    changes.sort_unstable();
    for change in changes {
        let key = match change.scope {
            Some(org) => hash(&(change.group, org))?,
            None => hash(&change.group)?,
        };
        if let Err(error) = advance(&mut tx, key).await {
            tx.rollback().await?;
            return Err(error);
        }
    }
    Ok(tx)
}

pub(super) async fn advance(conn: &mut Conn, key: DigestKey) -> Result<()> {
    let sql = match conn.dialect() {
        Dialect::MySql => {
            "INSERT INTO nuages_cache_generation(cache_key,generation) VALUES (?,1)
            ON DUPLICATE KEY UPDATE generation=generation+1"
        }
        _ => {
            "INSERT INTO nuages_cache_generation(cache_key,generation) VALUES (?,1)
            ON CONFLICT(cache_key) DO UPDATE SET generation=nuages_cache_generation.generation+1"
        }
    };
    let outcome = db::query(sql).bind(key.as_slice()).execute(conn).await?;
    // A suppressed upsert is not an invalidation. MySQL may report two
    // affected rows on the update branch, so only reject a missing write.
    if outcome.rows_affected() == 0 {
        return Err(Error::Storage);
    }
    Ok(())
}
