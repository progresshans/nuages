//! Compile the dependencies of a named result without fetching it. The
//! derive emits the same joins, target factories and collection steps as a
//! normal page. Only the parent count or existence probe reaches the driver.
use super::{
    BatchProjection, Column, JoinedQuery, ManyToMany, Model, Relation, Store, Transaction,
    batch_width, db, joined_order, reference, selected,
};
use crate::{
    Result,
    data::{ProjectionRoot, QuerySet},
};
use std::marker::PhantomData;

impl<M: Model> ProjectionRoot<'_, M> {
    /// A named target or through-table factory cannot depend on a hidden
    /// field. Validate the application's terms before adding a scope key.
    pub fn check_input(query: &QuerySet<M>) -> Result<()> {
        query.validate_child()
    }
}

#[doc(hidden)]
pub struct CheckBatches<'t, M> {
    tx: &'t mut Transaction,
    parent_binds: usize,
    marker: PhantomData<fn() -> M>,
}

impl<M: Model, V: Send + 'static> JoinedQuery<'_, M, V> {
    // Check every nested join through the normal SELECT writer. Prefetches
    // reapply their parent's predicates but not the parent's to-one joins.
    fn checked_binds(&self, tx: &mut Transaction) -> Result<(usize, usize)> {
        let query = tx.prepare(self.source)?;
        let dialect = tx.connection_mut().dialect();
        let mut sql = self.select_sql(tx, "")?;
        let joins = sql.bind_count();
        query.predicates(&mut sql, dialect)?;
        let predicates = sql.bind_count() - joins;
        sql.push(" ORDER BY ");
        joined_order(&mut sql, dialect, &self.order, &self.aliases, &query)?;
        super::super::aggregate::check_binds(&sql, dialect)?;
        Ok((predicates, sql.bind_count()))
    }

    #[doc(hidden)]
    pub fn __check_batches<'t>(&self, tx: &'t mut Transaction) -> Result<CheckBatches<'t, M>> {
        let (parent_binds, _) = self.checked_binds(tx)?;
        Ok(CheckBatches {
            tx,
            parent_binds,
            marker: PhantomData,
        })
    }
}

impl<M: Model> CheckBatches<'_, M> {
    fn targets<C: Model>(
        self,
        children: impl BatchProjection<C>,
        link_binds: usize,
    ) -> Result<Self> {
        // The parent key is selected internally for all batched collections.
        selected(Column::<M, M::Id>::__new(M::field("id")?))?;
        let child = children.__joined()?;
        let (_, child_binds) = child.checked_binds(self.tx)?;
        batch_width(
            self.tx.connection_mut().dialect(),
            self.parent_binds + link_binds + child_binds,
        )?;
        Ok(self)
    }

    pub fn prefetch<C: Model>(
        self,
        via: Column<C, impl Relation<M> + Store + 'static>,
        children: impl BatchProjection<C>,
    ) -> Result<Self> {
        reference::<C, M>(via)?;
        self.targets::<C>(children, 0)
    }

    pub fn prefetch_through<L: Model, C: Model>(
        self,
        links: &QuerySet<L>,
        from: Column<L, impl Relation<M> + Store + 'static>,
        to: Column<L, impl Relation<C> + Store + 'static>,
        children: impl BatchProjection<C>,
    ) -> Result<Self> {
        reference::<L, M>(from)?;
        reference::<L, C>(to)?;
        let links = self.tx.prepare(links)?;
        let dialect = self.tx.connection_mut().dialect();
        let mut sql = db::query("");
        links.conditions(&mut sql, dialect, 0)?;
        links.order(&mut sql, dialect)?;
        self.targets::<C>(children, sql.bind_count())
    }

    pub fn prefetch_many<L: Model, C: Model>(
        self,
        relation: ManyToMany<M, L, C>,
        links: &QuerySet<L>,
        children: impl BatchProjection<C>,
    ) -> Result<Self> {
        self.prefetch_through(links, relation.from, relation.to, children)
    }
}
