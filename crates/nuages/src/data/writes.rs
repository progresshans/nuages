//! Typed write terminals borrow the transaction selected by the caller.
use super::{
    Assignment, Column, HasColumns, Model, QuerySet, Store,
    current::{access, explicit_write},
    lookup::{Keys, Locked, Request, Shape},
};
use crate::{Error, Result, db::TxMode};
use std::collections::HashMap;

/// A lock plan built from an unrestricted or filtered storage query.
/// Run the lookup inside [super::atomic()] or a function marked with `#[atomic]`.
/// For an existing transaction, use [super::Transaction::run] or [crate::Command::run].
/// The caller keeps the lock until the surrounding transaction finishes.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name="shop.Stock", table="stock")]
/// struct Stock { id: Key<Self>, units: i64 }
///
/// #[atomic]
/// async fn reserve(id: Key<Stock>) -> Result<i64> {
///     let before = Stock::for_update().get(id).await?;
///     let count = Stock::filter(|s| s.id.eq(id) & s.units.gt(0))
///         .update_where(|s| s.units.set_expr(s.units.expr() - 1))
///         .await?;
///     if count == 0 { return Err(Error::Conflict("sold_out")); }
///     Ok(before.units - 1)
/// }
/// ```
#[must_use]
pub struct ForUpdate<M>(QuerySet<M>);

impl<M: Model> ForUpdate<M> {
    /// Lock one matching key or **all** distinct requested keys. The database
    /// receives keys in ascending order. A successful batch returns `Vec<M>`
    /// in input order. Repeated keys are invalid and a missing, filtered or
    /// out-of-scope key fails the entire lookup with [Error::NotFound].
    pub async fn get<K: Keys<M>>(&self, keys: K) -> Result<Locked<M, K>> {
        match K::Shape::request::<M, M, Vec<M>>(keys.input()) {
            Request::One(id, finish) => {
                let row = explicit_write(async |tx| tx.lock(&self.0, id).await).await?;
                Ok(finish(row))
            }
            Request::Many(ids, finish) => {
                let rows = explicit_write(async |tx| tx.lock_many(&self.0, ids).await).await?;
                Ok(finish(request_order(ids, rows)?))
            }
        }
    }
}

// The low-level lock_many API keeps its sorted output. Reorder these owned
// rows in place. Already sorted requests need neither a map nor a second Vec.
fn request_order<M: Model>(ids: &[M::Id], mut rows: Vec<M>) -> Result<Vec<M>> {
    if ids.len() != rows.len() {
        return Err(Error::Storage);
    }
    if !rows.iter().map(Model::id).eq(ids.iter().copied()) {
        let mut positions: HashMap<_, _> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| (row.id(), i))
            .collect();
        for (target, id) in ids.iter().enumerate() {
            let current = positions.remove(id).ok_or(Error::Storage)?;
            if current != target {
                rows.swap(target, current);
                positions.insert(rows[current].id(), current);
            }
        }
    }
    Ok(rows)
}

impl<M> From<Assignment<M>> for Vec<Assignment<M>> {
    fn from(assignment: Assignment<M>) -> Self {
        vec![assignment]
    }
}

impl<M: Model> QuerySet<M> {
    /// Keep all predicates and the current organization when locking by key.
    /// Projections and bounded row selections cannot be converted to locks.
    pub fn for_update(self) -> ForUpdate<M> {
        ForUpdate(self)
    }

    /// Write one value per matching key, preserving this query’s predicates.
    /// All batches use one transaction. Missing keys and versioned models
    /// follow [super::Transaction::set_many].
    pub async fn set_many<T: Store>(
        &self,
        column: Column<M, T>,
        changes: Vec<(M::Id, T)>,
    ) -> Result<usize> {
        access(TxMode::Write, async move |tx| {
            tx.set_many(self, column, changes).await
        })
        .await
    }

    /// Update every matching row in one write transaction. An enclosing
    /// transaction is reused. Otherwise this operation commits on success.
    /// The selector produces one assignment or an array or vector of them.
    /// Versioned models require keyed writes with an expected revision.
    pub fn update_where<A: Into<Vec<Assignment<M>>>>(
        &self,
        select: impl FnOnce(&M::Columns) -> A,
    ) -> impl Future<Output = Result<u64>> + Send
    where
        M: HasColumns,
    {
        self.update_where_expr(select(M::cols()))
    }

    /// Apply one or more prepared assignments with the same write checks.
    pub fn update_where_expr(
        &self,
        values: impl Into<Vec<Assignment<M>>>,
    ) -> impl Future<Output = Result<u64>> + Send {
        let values = values.into();
        async move {
            access(TxMode::Write, async |tx| {
                tx.update_where(self, values).await
            })
            .await
        }
    }
}
