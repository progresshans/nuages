//! Initial selection for a loaded row. A named result contributes only its
//! own selected columns and requested to-one joins. No whole model is
//! decoded as an intermediate value for a named child.
use super::super::{JoinedQuery, Selected, SelectedFields};
use super::{Expansion, Layout, LoadModel};
use crate::{
    Result,
    data::{BatchResult, Model, ProjectionRoot, QuerySet, Row, Store, Transaction},
};
use std::marker::PhantomData;

pub trait Input<M: Model> {
    type Value: Send + 'static;
    fn check(query: &QuerySet<M>, tx: &mut Transaction) -> Result<()>;
    fn project(query: &QuerySet<M>, level: usize) -> Result<JoinedQuery<'_, M, Self::Value>>;
}

pub struct Full;
impl<M: LoadModel> Input<M> for Full {
    type Value = M;

    fn check(_: &QuerySet<M>, _: &mut Transaction) -> Result<()> {
        for field in M::FIELDS {
            super::super::super::change::readable::<M>(field)?;
        }
        Ok(())
    }

    fn project(query: &QuerySet<M>, level: usize) -> Result<JoinedQuery<'_, M, M>> {
        let fields =
            SelectedFields::new(level, &format!("load{level}_"), M::FIELDS.iter().collect());
        Ok(JoinedQuery::from_fields(
            query,
            Selected {
                fields,
                decode: M::__decode_loaded,
            },
        ))
    }
}

pub struct View<V>(PhantomData<fn() -> V>);
impl<M: Model, V: BatchResult<M>> Input<M> for View<V> {
    type Value = V;

    fn check(query: &QuerySet<M>, tx: &mut Transaction) -> Result<()> {
        V::__validate(query, tx)?;
        // Validate child joins even if the parent page will be empty.
        Self::project(query, 0)?.select_sql(tx, "")?;
        Ok(())
    }

    fn project(query: &QuerySet<M>, level: usize) -> Result<JoinedQuery<'_, M, V>> {
        let mut joined = V::__plan(ProjectionRoot { query, level })?;
        // To-one projection order must not reorder the outer page or
        // supersede the explicit order of a collection's child query.
        joined.order.clear();
        Ok(joined)
    }
}

impl<M: Model, V: BatchResult<M> + Sync> Layout<M> for View<V> {
    type Input = Self;
    type Draft = V;
    type Row = V;
    const BATCH: bool = false;
    const NEEDS_KEY_ALIAS: bool = true;

    fn key(_: &Self::Draft, row: &Row) -> Result<M::Id> {
        M::Id::read(row, "$load_key")
    }

    fn check(_: &QuerySet<M>, _: &mut Transaction) -> Result<()> {
        Ok(())
    }

    fn join(plan: JoinedQuery<'_, M, V>) -> Result<JoinedQuery<'_, M, V>> {
        Ok(plan)
    }

    fn expand<'a>(_: &'a mut Transaction, _: &'a QuerySet<M>, _: Vec<&'a mut V>) -> Expansion<'a> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn finish(row: V) -> Result<V> {
        Ok(row)
    }
}
