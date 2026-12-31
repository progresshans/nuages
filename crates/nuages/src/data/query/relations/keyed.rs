//! A joined or prefetched selection by primary key. Keep the unexpanded
//! parent query for child scope checks, and deduplicate the keys before SQL.
use super::{
    BatchProjection, Bounds, Column, JoinedQuery, ManyToMany, Membership, Model, QuerySet,
    Relation, Result, Row, Store, Transaction, ident, reference, selected,
};
use crate::data::{keyed_rows, rows::KeyedRows};
use std::{collections::HashMap, hash::Hash};

/// The regular page owns one vector per parent. A positional read owns one
/// vector per matched slot, including duplicates. Neither path clones a DTO.
pub(super) trait Collect<K, T>: Send {
    fn child(&mut self, key: K, decode: impl Fn() -> Result<T>) -> Result<()>;
}

impl<K: Eq + Hash + Send, T: Send> Collect<K, T> for HashMap<K, Vec<T>> {
    fn child(&mut self, key: K, decode: impl Fn() -> Result<T>) -> Result<()> {
        self.entry(key).or_default().push(decode()?);
        Ok(())
    }
}

impl<K: Eq + Hash + Send, V: Send, T: Send> Collect<K, T> for KeyedRows<K, (V, Vec<T>)> {
    fn child(&mut self, key: K, decode: impl Fn() -> Result<T>) -> Result<()> {
        self.visit(key, |(_, children)| {
            children.push(decode()?);
            Ok(())
        })
    }
}

#[doc(hidden)]
pub struct Positions<'t, 'q, M: Model, V> {
    tx: &'t mut Transaction,
    parents: &'q QuerySet<M>,
    matched: Vec<M::Id>,
    rows: KeyedRows<M::Id, V>,
}

impl<'q, M: Model, V: Send + 'static> JoinedQuery<'q, M, V> {
    #[doc(hidden)]
    pub async fn __keys<'t>(
        &self,
        tx: &'t mut Transaction,
        ids: &[M::Id],
    ) -> Result<Positions<'t, 'q, M, V>> {
        let source = tx.prepare(self.source)?;
        let key = Column::<M, M::Id>::__new(M::field("id")?);
        let column = format!("q0.{} AS \"$parent\", ", ident(selected(key)?.column));
        let dialect = tx.connection_mut().dialect();
        // Compile once even for [] to check the full set of joined fields.
        let mut sql = self.select_sql(tx, &column)?;
        let width = source.key_capacity(dialect, sql.bind_count())?;
        let (keys, mut rows) = keyed_rows(ids);
        let mut matched = Vec::with_capacity(keys.len());
        let mut chunks = keys.chunks(width).peekable();
        while let Some(batch) = chunks.next() {
            source
                .refine(key.is_in(batch.iter().copied()))
                .predicates(&mut sql, dialect)?;
            sql.collect_rows(tx.connection_mut(), |raw| {
                let row = Row(raw);
                let id = M::Id::read(&row, "$parent")?;
                matched.push(id);
                rows.insert(id, (self.decode)(&row)?, |_| (self.decode)(&row))
            })
            .await?;
            if chunks.peek().is_none() {
                break;
            }
            sql = self.select_sql(tx, &column)?;
        }
        Ok(Positions {
            tx,
            parents: self.source,
            matched,
            rows,
        })
    }
}

impl<'t, 'q, M: Model, V: Send> Positions<'t, 'q, M, V> {
    async fn children<C: Model, L: Model, S: BatchProjection<C>>(
        self,
        via: &'static super::Field,
        through: Option<(&QuerySet<L>, &'static super::Field, Membership)>,
        children: S,
    ) -> Result<Positions<'t, 'q, M, (V, Vec<S::Output>)>> {
        let rows = self.rows.map(|row| (row, Vec::new()));
        let rows = self
            .tx
            .collect_related::<M, C, L, _, _>(
                self.parents,
                &self.matched,
                via,
                through,
                children,
                Bounds::default(),
                rows,
            )
            .await?;
        Ok(Positions {
            tx: self.tx,
            parents: self.parents,
            matched: self.matched,
            rows,
        })
    }

    pub async fn prefetch<C: Model, S: BatchProjection<C>>(
        self,
        via: Column<C, impl Relation<M> + Store + 'static>,
        children: S,
    ) -> Result<Positions<'t, 'q, M, (V, Vec<S::Output>)>> {
        self.children::<C, C, S>(reference::<C, M>(via)?, None, children)
            .await
    }

    pub async fn prefetch_through<L: Model, C: Model, S: BatchProjection<C>>(
        self,
        links: &QuerySet<L>,
        from: Column<L, impl Relation<M> + Store + 'static>,
        to: Column<L, impl Relation<C> + Store + 'static>,
        children: S,
    ) -> Result<Positions<'t, 'q, M, (V, Vec<S::Output>)>> {
        self.children::<C, L, S>(
            reference::<L, M>(from)?,
            Some((links, reference::<L, C>(to)?, Membership::Links)),
            children,
        )
        .await
    }

    pub async fn prefetch_many<L: Model, C: Model, S: BatchProjection<C>>(
        self,
        relation: ManyToMany<M, L, C>,
        links: &QuerySet<L>,
        children: S,
    ) -> Result<Positions<'t, 'q, M, (V, Vec<S::Output>)>> {
        self.prefetch_through(links, relation.from, relation.to, children)
            .await
    }

    pub fn __into_slots(self) -> Vec<Option<V>> {
        self.rows.items
    }
}
