//! Each selected field supplies one typed fragment. A JOIN contributes its
//! decoding to the parent's SQL. A batch contributes a placeholder that is
//! filled for the entire selected slice before any row reaches the caller.
use super::super::{Membership, batch_width, eager::JoinVia, reference};
use super::{
    Auto, Batch, Expansion, Layout, LoadModel, Missing, check_target,
    plan::{Key as PathKey, child},
    record,
    selection::{Filtered, Many, One, Original},
};
use crate::{
    Error, Result,
    data::{
        Bounds, Column, JoinedQuery, Key, ManyToMany, Model, QuerySet, RecordKey, Ref, Relation,
        Row, Store, Transaction, UuidKey, UuidRef,
        paths::{CollectionLink, Declared, Reference, Slot as FieldSlot},
    },
};
use std::{collections::HashMap, sync::Arc};

#[doc(hidden)]
pub trait Slot<M: Model, const I: usize>: 'static {
    type Draft: Send + 'static;
    type Output: Send + Sync + 'static;
    const BATCH: bool;
    fn check(source: &QuerySet<M>, tx: &mut Transaction) -> Result<()>;
    fn join<V: Send + 'static>(
        plan: JoinedQuery<'_, M, V>,
    ) -> Result<JoinedQuery<'_, M, (V, Self::Draft)>>;
    fn expand<'a>(
        tx: &'a mut Transaction,
        source: &'a QuerySet<M>,
        rows: Vec<(&'a M, &'a mut Self::Draft)>,
    ) -> Expansion<'a>;
    fn finish(draft: Self::Draft) -> Result<Self::Output>;
}

impl<M: Model, const I: usize> Slot<M, I> for Missing {
    type Draft = Self;
    type Output = Self;
    const BATCH: bool = false;
    fn check(_: &QuerySet<M>, _: &mut Transaction) -> Result<()> {
        Ok(())
    }
    fn join<V: Send + 'static>(
        plan: JoinedQuery<'_, M, V>,
    ) -> Result<JoinedQuery<'_, M, (V, Self)>> {
        Ok(plan.__map(|row| (row, Missing)))
    }
    fn expand<'a>(
        _: &'a mut Transaction,
        _: &'a QuerySet<M>,
        _: Vec<(&'a M, &'a mut Self)>,
    ) -> Expansion<'a> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn finish(value: Self) -> Result<Self> {
        Ok(value)
    }
}

// The FK alone controls optionality. Failing to resolve a required target
// must neither create a partially decoded model nor silently drop a parent.
pub trait Presence: Reference + Copy {
    type Output<V: Send + Sync + 'static>: Send + Sync + 'static;
    fn id(self) -> Option<<Self::Target as Model>::Id>;
    fn wrap<V: Send + Sync + 'static>(row: Option<V>) -> Result<Self::Output<V>>;
}
macro_rules! presence {
    ($fk:ident, $id:ident) => {
        impl<T: Model<Id = $id<T>>> Presence for $fk<T> {
            type Output<V: Send + Sync + 'static> = V;
            fn id(self) -> Option<T::Id> {
                Some(self.id())
            }
            fn wrap<V: Send + Sync + 'static>(row: Option<V>) -> Result<V> {
                row.ok_or(Error::NotFound)
            }
        }
        impl<T: Model<Id = $id<T>>> Presence for Option<$fk<T>> {
            type Output<V: Send + Sync + 'static> = Option<V>;
            fn id(self) -> Option<T::Id> {
                self.map($fk::id)
            }
            fn wrap<V: Send + Sync + 'static>(row: Option<V>) -> Result<Option<V>> {
                Ok(row)
            }
        }
    };
}
presence!(Ref, Key);
presence!(UuidRef, UuidKey);

pub trait Resolve<R: Presence>: 'static {
    type Loaded<V: Send + Sync + 'static>: Send + Sync + 'static;
    fn resolve<V: Send + Sync + 'static>(value: Option<V>) -> Result<Self::Loaded<V>>;
}
impl<R: Presence> Resolve<R> for Original {
    type Loaded<V: Send + Sync + 'static> = R::Output<V>;
    fn resolve<V: Send + Sync + 'static>(value: Option<V>) -> Result<Self::Loaded<V>> {
        R::wrap(value)
    }
}
// An explicit child query can hide a required target. Preserve the parent
// and reflect that possibility in the returned field's type.
impl<R: Presence> Resolve<R> for Filtered {
    type Loaded<V: Send + Sync + 'static> = Option<V>;
    fn resolve<V: Send + Sync + 'static>(value: Option<V>) -> Result<Self::Loaded<V>> {
        Ok(value)
    }
}

impl<M, R, S, Policy: Resolve<R>, const I: usize> Slot<M, I> for One<R, Auto, S, Policy>
where
    M: FieldSlot<R, I>,
    R: Presence,
    R::Target: LoadModel,
    S: Layout<R::Target>,
{
    type Draft = Option<S::Draft>;
    type Output = Policy::Loaded<S::Row>;
    const BATCH: bool = S::BATCH;

    fn check(source: &QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        reference::<M, R::Target>(M::COLUMN)?;
        let target = child::<M, R::Target>(source, PathKey::Field(I))?;
        check_target::<R::Target, S>(&target.query, tx)
    }

    fn join<V: Send + 'static>(
        plan: JoinedQuery<'_, M, V>,
    ) -> Result<JoinedQuery<'_, M, (V, Self::Draft)>> {
        let via = reference::<M, R::Target>(M::COLUMN)?;
        let target = child::<M, R::Target>(plan.source, PathKey::Field(I))?;
        let child = record::<R::Target, S>(&target.query, plan.next_alias())?;
        plan.join(child, JoinVia::Forward(via), false, Ok)
    }

    fn expand<'a>(
        tx: &'a mut Transaction,
        source: &'a QuerySet<M>,
        rows: Vec<(&'a M, &'a mut Self::Draft)>,
    ) -> Expansion<'a> {
        Box::pin(async move {
            let rows = rows
                .into_iter()
                .filter_map(|(_, slot)| slot.as_mut())
                .collect();
            let target = child::<M, R::Target>(source, PathKey::Field(I))?;
            S::expand(tx, &target.query, rows).await
        })
    }

    fn finish(draft: Self::Draft) -> Result<Self::Output> {
        Policy::resolve(draft.map(S::finish).transpose()?)
    }
}

// One target can be shared across multiple parents on this page. Bucket by
// the typed FK and read each key once. The target query still binds its
// organization and validates every child path, even on an empty range.
async fn targets<T: LoadModel, S: Layout<T>>(
    tx: &mut Transaction,
    query: &QuerySet<T>,
    mut keys: Vec<T::Id>,
) -> Result<HashMap<T::Id, Arc<S::Row>>> {
    keys.sort_unstable_by_key(|key| key.object_id());
    keys.dedup();
    let prepared = tx.prepare(query)?;
    let joined = record::<T, S>(query, 0)?;
    let dialect = tx.connection_mut().dialect();
    let statement = |tx: &mut Transaction| {
        // A named child need not include its primary key. Keep a private
        // alias for grouping within this one scoped batch.
        let key = if S::NEEDS_KEY_ALIAS {
            "q0.id AS \"$load_key\", "
        } else {
            ""
        };
        let mut sql = joined.select_sql(tx, key)?;
        prepared.predicates(&mut sql, dialect)?;
        Ok::<_, Error>(sql)
    };
    let mut sql = statement(tx)?;
    let width = batch_width(dialect, sql.bind_count())?;
    let field = T::field("id")?;
    let mut drafts = Vec::with_capacity(keys.len());
    let mut batches = keys.chunks(width).peekable();
    while let Some(batch) = batches.next() {
        let ids: Vec<_> = batch.iter().map(|key| key.object_id()).collect();
        super::super::super::through::restrict_keys(&mut sql, dialect, field, &ids);
        drafts.extend(
            sql.collect_rows(tx.connection_mut(), |row| {
                let row = Row(row);
                let draft = (joined.decode)(&row)?;
                Ok((S::key(&draft, &row)?, draft))
            })
            .await?,
        );
        if batches.peek().is_none() {
            break;
        }
        sql = statement(tx)?;
    }
    if S::BATCH && !drafts.is_empty() {
        S::expand(tx, query, drafts.iter_mut().map(|(_, row)| row).collect()).await?;
    }
    drafts
        .into_iter()
        .map(|(key, draft)| Ok((key, Arc::new(S::finish(draft)?))))
        .collect()
}

impl<M, R, S, Policy: Resolve<R>, const I: usize> Slot<M, I> for One<R, Batch, S, Policy>
where
    M: FieldSlot<R, I>,
    R: Presence,
    R::Target: LoadModel,
    S: Layout<R::Target>,
{
    type Draft = Option<Arc<S::Row>>;
    type Output = Policy::Loaded<Arc<S::Row>>;
    const BATCH: bool = true;

    fn check(source: &QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        <One<R, Auto, S, Policy> as Slot<M, I>>::check(source, tx)
    }
    fn join<V: Send + 'static>(
        plan: JoinedQuery<'_, M, V>,
    ) -> Result<JoinedQuery<'_, M, (V, Self::Draft)>> {
        Ok(plan.__map(|row| (row, None)))
    }
    fn expand<'a>(
        tx: &'a mut Transaction,
        source: &'a QuerySet<M>,
        rows: Vec<(&'a M, &'a mut Self::Draft)>,
    ) -> Expansion<'a> {
        Box::pin(async move {
            let ids = rows
                .iter()
                .filter_map(|(row, _)| row.reference_value().id())
                .collect();
            let target = child::<M, R::Target>(source, PathKey::Field(I))?;
            let by_id = targets::<R::Target, S>(tx, &target.query, ids).await?;
            for (row, slot) in rows {
                *slot = row
                    .reference_value()
                    .id()
                    .and_then(|id| by_id.get(&id).cloned());
            }
            Ok(())
        })
    }
    fn finish(draft: Self::Draft) -> Result<Self::Output> {
        Policy::resolve(draft)
    }
}

#[doc(hidden)]
pub struct ChildWindow(Bounds);

#[doc(hidden)]
pub trait CollectionSource<M: Model, T: Model>: Copy + Send + Sync {
    fn describe(self) -> CollectionLink<M, T>;
    fn check(self, tx: &mut Transaction) -> Result<()>;
    fn fetch<V: Send + 'static>(
        self,
        tx: &mut Transaction,
        parents: &QuerySet<M>,
        keys: &[M::Id],
        child: JoinedQuery<'_, T, V>,
        window: ChildWindow,
    ) -> impl Future<Output = Result<HashMap<M::Id, Vec<V>>>> + Send;
}

impl<M: Model, T: Model, R: Relation<M> + Store + 'static> CollectionSource<M, T> for Column<T, R> {
    fn describe(self) -> CollectionLink<M, T> {
        CollectionLink::reverse(self)
    }
    fn check(self, _: &mut Transaction) -> Result<()> {
        reference::<T, M>(self).map(drop)
    }
    async fn fetch<V: Send + 'static>(
        self,
        tx: &mut Transaction,
        parents: &QuerySet<M>,
        keys: &[M::Id],
        child: JoinedQuery<'_, T, V>,
        window: ChildWindow,
    ) -> Result<HashMap<M::Id, Vec<V>>> {
        let field = reference::<T, M>(self)?;
        tx.related_rows::<M, T, T, _>(parents, keys, field, None, child, window.0)
            .await
    }
}

impl<M: Model, L: Model, T: Model> CollectionSource<M, T> for ManyToMany<M, L, T> {
    fn describe(self) -> CollectionLink<M, T> {
        CollectionLink::through(self)
    }
    fn check(self, tx: &mut Transaction) -> Result<()> {
        reference::<L, M>(self.from)?;
        reference::<L, T>(self.to)?;
        tx.prepare(&L::query()).map(drop)
    }
    async fn fetch<V: Send + 'static>(
        self,
        tx: &mut Transaction,
        parents: &QuerySet<M>,
        keys: &[M::Id],
        child: JoinedQuery<'_, T, V>,
        window: ChildWindow,
    ) -> Result<HashMap<M::Id, Vec<V>>> {
        let from = reference::<L, M>(self.from)?;
        let to = reference::<L, T>(self.to)?;
        tx.related_rows(
            parents,
            keys,
            from,
            Some((&L::query(), to, Membership::Targets)),
            child,
            window.0,
        )
        .await
    }
}

impl<M: Declared<T, I>, T: LoadModel, S: Layout<T>, const I: usize> Slot<M, I> for Many<T, S> {
    type Draft = Option<Arc<[S::Row]>>;
    type Output = Arc<[S::Row]>;
    const BATCH: bool = true;

    fn check(source: &QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        super::super::selected(Column::<M, M::Id>::__new(M::field("id")?))?;
        M::source().check(tx)?;
        let target = child::<M, T>(source, PathKey::Collection(I))?;
        check_target::<T, S>(&target.query, tx)
    }
    fn join<V: Send + 'static>(
        plan: JoinedQuery<'_, M, V>,
    ) -> Result<JoinedQuery<'_, M, (V, Self::Draft)>> {
        Ok(plan.__map(|row| (row, None)))
    }
    fn expand<'a>(
        tx: &'a mut Transaction,
        parents: &'a QuerySet<M>,
        rows: Vec<(&'a M, &'a mut Self::Draft)>,
    ) -> Expansion<'a> {
        Box::pin(async move {
            let keys: Vec<_> = rows.iter().map(|(model, _)| model.id()).collect();
            let target = child::<M, T>(parents, PathKey::Collection(I))?;
            let child = record::<T, S>(&target.query, 0)?;
            let mut groups = M::source()
                .fetch(tx, parents, &keys, child, ChildWindow(target.bounds))
                .await?;
            if S::BATCH {
                let items = groups.values_mut().flatten().collect();
                S::expand(tx, &target.query, items).await?;
            }
            // Several joined parents can share one intermediate row. Attach
            // its children everywhere without requiring Clone on the model.
            let complete: HashMap<_, Arc<[S::Row]>> = groups
                .into_iter()
                .map(|(key, children)| {
                    let values = children
                        .into_iter()
                        .map(S::finish)
                        .collect::<Result<Vec<_>>>()?;
                    Ok((key, Arc::from(values)))
                })
                .collect::<Result<_>>()?;
            for (parent, slot) in rows {
                if let Some(children) = complete.get(&parent.id()) {
                    *slot = Some(children.clone());
                }
            }
            Ok(())
        })
    }
    fn finish(draft: Self::Draft) -> Result<Self::Output> {
        Ok(draft.unwrap_or_default())
    }
}
