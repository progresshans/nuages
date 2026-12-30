//! Mutate a pure through table on the application transaction. The selected
//! parent is the serialization point for all changes made through this API.
use super::Transaction;
use crate::{
    Error, Result,
    data::{Column, Field, Filter, Model, QuerySet, RecordKey, Relation, Store},
};
use std::collections::BTreeSet;

/// Number of actual edge changes. An idempotent call returns two zeroes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RelationChanges {
    pub added: usize,
    pub removed: usize,
}

/// A single parent's relation set. Construct with [Transaction::through].
/// Each operation reads current links under lock, including earlier changes
/// in the same transaction. The handle never commits the transaction.
pub struct Through<'a, P: Model, L, T> {
    tx: &'a mut Transaction,
    parents: QuerySet<P>,
    parent: P::Id,
    links: QuerySet<L>,
    from: &'static Field,
    to: &'static Field,
    targets: QuerySet<T>,
}

#[derive(Clone, Copy, PartialEq)]
enum Edit {
    Add,
    Remove,
    Replace,
}

impl Transaction {
    /// Bind a many-to-many set to two application queries and the current
    /// organization. All three models must allow direct storage access.
    /// The link must have a unique key on the two required references (and
    /// organization for scoped links), with no extra business columns.
    /// For quantities, roles or audited links use their own domain command.
    ///
    /// An error or cancellation while applying a change prevents commit.
    /// Wrap recoverable operations in [Self::savepoint].
    pub fn through<P: Model, L: Model, T: Model>(
        &mut self,
        parents: &QuerySet<P>,
        parent: impl RecordKey<P>,
        from: Column<L, impl Relation<P> + Store + 'static>,
        to: Column<L, impl Relation<T> + Store + 'static>,
        targets: &QuerySet<T>,
    ) -> Result<Through<'_, P, L, T>> {
        self.require_write()?;
        self.authorize::<L>()?;
        let parents = self.prepare(parents)?.into_owned();
        let targets = self.prepare(targets)?.into_owned();
        #[cfg(feature = "images")]
        if self.storage.command_image == Some(std::any::TypeId::of::<L>()) {
            return Err(Error::Invalid("through links cannot own images"));
        }
        if !from.references::<P>() || !to.references::<T>() {
            return Err(Error::Invalid("through reference"));
        }
        let (from, to) = (from.field(), to.field());
        if from.name == to.name
            || [from, to]
                .iter()
                .any(|field| field.nullable || field.from_actor || Some(field.name) == L::SCOPE)
        {
            return Err(Error::Invalid(
                "through needs two distinct required references",
            ));
        }
        if L::FIELDS.iter().any(|field| {
            !field.kind.is_key() && field != from && field != to && Some(field.name) != L::SCOPE
        }) {
            return Err(Error::Invalid("through links cannot have payload columns"));
        }
        if !L::UNIQUE.iter().any(|key| {
            key.len() == 2 + usize::from(L::SCOPE.is_some())
                && key.contains(&from.name)
                && key.contains(&to.name)
                && L::SCOPE.is_none_or(|scope| key.contains(&scope))
        }) {
            return Err(Error::Invalid("through links require a unique pair"));
        }
        let parent = parent.into();
        let links = QuerySet::new(Filter::<L>::eq(from, parent.json())?).in_scope(self.scope)?;
        Ok(Through {
            tx: self,
            parents,
            parent,
            links,
            from,
            to,
            targets,
        })
    }
}

impl<P: Model, L: Model, T: Model> Through<'_, P, L, T> {
    /// Add each missing link once, preserving already linked rows.
    pub async fn add(&mut self, ids: &[T::Id]) -> Result<RelationChanges> {
        self.change(Edit::Add, ids).await
    }

    /// Unlink the given targets. Unlinked but eligible targets are a no-op.
    pub async fn remove(&mut self, ids: &[T::Id]) -> Result<RelationChanges> {
        self.change(Edit::Remove, ids).await
    }

    /// Keep exactly these targets, preserving the IDs of retained links.
    /// Every existing and requested target must match the target query.
    /// An empty slice clears the set.
    pub async fn replace(&mut self, ids: &[T::Id]) -> Result<RelationChanges> {
        self.change(Edit::Replace, ids).await
    }

    async fn change(&mut self, edit: Edit, ids: &[T::Id]) -> Result<RelationChanges> {
        self.tx.require_write()?;
        let requested = ids.iter().map(|id| id.object_id()).collect::<BTreeSet<_>>();
        // Keep rollback_only set if a statement fails or the future is dropped.
        self.tx.rollback_only = true;
        let db = &mut self.tx.inner;
        let parent = self.parent.object_id();
        self.parents.lock_link_keys(db, &[parent]).await?;
        let mut keys = requested.iter().copied().collect::<Vec<_>>();
        let subset = (edit != Edit::Replace).then_some(keys.as_slice());
        let current = self.links.link_targets::<T>(db, self.to, subset).await?;
        // A filtered replace must never remove an existing link whose target
        // is now outside the caller's scope. Check both sides before writing.
        if edit == Edit::Replace {
            keys.extend(current.difference(&requested).copied());
            keys.sort_unstable();
        }
        self.targets.lock_link_keys(db, &keys).await?;
        let remove = match edit {
            Edit::Add => Vec::new(),
            Edit::Remove => current.iter().copied().collect(),
            Edit::Replace => current.difference(&requested).copied().collect(),
        };
        self.links.unlink(db, self.to, &remove).await?;
        let added = if edit == Edit::Remove {
            0
        } else {
            self.links
                .link(
                    db,
                    self.from,
                    parent,
                    self.to,
                    requested.difference(&current).copied(),
                )
                .await?
        };
        #[cfg(feature = "cache")]
        if added > 0 || !remove.is_empty() {
            self.tx.cache_changed::<L>();
        }
        self.tx.rollback_only = false;
        Ok(RelationChanges {
            added,
            removed: remove.len(),
        })
    }
}
