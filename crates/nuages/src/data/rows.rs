//! Positional reads and ordered ranges have different result shapes. Never
//! coerce a limited query back to an unlimited write or aggregate target.
use super::{Model, QuerySet};
use crate::db::{Dialect, Statement};
use std::{collections::HashMap, hash::Hash, marker::PhantomData, ops::Deref};

/// Positional lookups read each distinct key once, even across SQL batches.
/// Keep one slot inline so a non-repeated key needs no extra allocation.
pub(crate) struct KeyedRows<K, V> {
    positions: HashMap<K, (usize, Vec<usize>)>,
    pub(crate) items: Vec<Option<V>>,
}

pub(crate) fn keyed_rows<K: Clone + Eq + Hash, V>(ids: &[K]) -> (Vec<K>, KeyedRows<K, V>) {
    let mut keys = Vec::new();
    let mut positions = HashMap::new();
    for (index, id) in ids.iter().cloned().enumerate() {
        match positions.entry(id) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                keys.push(slot.key().clone());
                slot.insert((index, Vec::new()));
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => slot.get_mut().1.push(index),
        }
    }
    let items = ids.iter().map(|_| None).collect();
    (keys, KeyedRows { positions, items })
}

impl<K: Eq + Hash, V> KeyedRows<K, V> {
    pub(super) fn map<T>(self, mut convert: impl FnMut(V) -> T) -> KeyedRows<K, T> {
        KeyedRows {
            positions: self.positions,
            items: self
                .items
                .into_iter()
                .map(|row| row.map(&mut convert))
                .collect(),
        }
    }

    pub(super) fn visit(
        &mut self,
        id: K,
        mut apply: impl FnMut(&mut V) -> crate::Result<()>,
    ) -> crate::Result<()> {
        let (first, others) = self.positions.get(&id).ok_or(crate::Error::Storage)?;
        for &position in std::iter::once(first).chain(others) {
            apply(self.items[position].as_mut().ok_or(crate::Error::Storage)?)?;
        }
        Ok(())
    }

    pub(crate) fn insert(
        &mut self,
        id: K,
        value: V,
        repeat: impl Fn(&V) -> crate::Result<V>,
    ) -> crate::Result<()> {
        let (first, others) = self.positions.get(&id).ok_or(crate::Error::Storage)?;
        for &position in others {
            self.items[position] = Some(repeat(&value)?);
        }
        self.items[*first] = Some(value);
        Ok(())
    }
}

/// A read-only range over a model query. Use [super::Transaction::all],
/// [super::Transaction::stream] or [super::Transaction::preview_all].
/// Set filters and ordering on the query before choosing the range.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// fn cannot_ignore_limit<M: Model>(query: QuerySet<M>) {
///     let _: &QuerySet<M> = &query.limit(3);
/// }
/// ```
#[must_use]
pub struct BoundedRows<M, Q = QuerySet<M>> {
    pub(crate) query: Q,
    pub(crate) bounds: Bounds,
    marker: PhantomData<fn() -> M>,
}

impl<M, Q: Clone> Clone for BoundedRows<M, Q> {
    fn clone(&self) -> Self {
        Self {
            query: self.query.clone(),
            bounds: self.bounds,
            marker: PhantomData,
        }
    }
}

impl<M: Model> QuerySet<M> {
    /// Return at most `count` rows, with no page lookahead. Zero selects no rows.
    pub fn limit(self, count: u32) -> BoundedRows<M> {
        BoundedRows::new(self).limit(count)
    }

    /// Skip the first `count` ordered rows. Without a limit, read the rest.
    pub fn offset(self, count: u32) -> BoundedRows<M> {
        BoundedRows::new(self).offset(count)
    }
}

impl<M, Q> BoundedRows<M, Q> {
    pub(crate) fn new(query: Q) -> Self {
        Self {
            query,
            bounds: Bounds::default(),
            marker: PhantomData,
        }
    }

    /// Set or replace the maximum number of rows, keeping the offset.
    pub fn limit(mut self, count: u32) -> Self {
        self.bounds.limit = Some(count);
        self
    }

    /// Set or replace the number of rows to skip, keeping the limit.
    pub fn offset(mut self, count: u32) -> Self {
        self.bounds.offset = Some(count);
        self
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Bounds {
    pub(crate) limit: Option<u32>,
    pub(crate) offset: Option<u32>,
}

/// Internal read request for derived results. Only numbered pages need
/// one additional row. A range, including an unbounded one, is exact.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct ProjectionWindow(pub(crate) ProjectionSpan);

#[derive(Clone, Copy)]
pub(crate) enum ProjectionSpan {
    Page(u32, u32),
    Rows(Bounds),
}

impl ProjectionWindow {
    pub(crate) fn page(number: u32, size: u32) -> Self {
        Self(ProjectionSpan::Page(number, size))
    }

    pub(crate) fn rows(bounds: Bounds) -> Self {
        Self(ProjectionSpan::Rows(bounds))
    }
}

impl Bounds {
    pub(crate) const FIRST: Self = Self {
        limit: Some(1),
        offset: None,
    };

    pub(crate) fn resource_limit(self, maximum: u32) -> crate::Result<u32> {
        let size = self
            .limit
            .ok_or(crate::Error::Invalid("set a limit for resource rows"))?;
        if size > maximum {
            return Err(crate::Error::Invalid("limit exceeds resource page size"));
        }
        Ok(size)
    }

    pub(super) fn apply(self, sql: &mut Statement, dialect: Dialect) {
        if let Some(limit) = self.limit {
            sql.push(" LIMIT ").push_bind(i64::from(limit));
        } else if self.offset.is_some() {
            // SQLite and MySQL require a LIMIT to express a bare OFFSET.
            match dialect {
                Dialect::Sqlite => {
                    sql.push(" LIMIT -1");
                }
                Dialect::MySql => {
                    sql.push(" LIMIT 18446744073709551615");
                }
                Dialect::Postgres => {}
            }
        }
        if let Some(offset) = self.offset {
            sql.push(" OFFSET ").push_bind(i64::from(offset));
        }
    }
}

/// Inputs for reading complete model rows, either a [QuerySet] or [BoundedRows].
/// The transaction checks the underlying query before applying the bounds.
pub trait ModelRows<M: Model>: sealed::Source<M> {}
impl<M: Model, T: sealed::Source<M>> ModelRows<M> for T {}

// Keep the underlying query private, including for generic ModelRows callers.
pub struct Plan<'a, M> {
    pub(super) query: &'a QuerySet<M>,
    pub(super) bounds: Bounds,
}

mod sealed {
    use super::*;

    pub trait Source<M> {
        fn row_plan(&self) -> Plan<'_, M>;
    }

    impl<M> Source<M> for QuerySet<M> {
        fn row_plan(&self) -> Plan<'_, M> {
            Plan {
                query: self,
                bounds: Bounds::default(),
            }
        }
    }

    impl<M> Source<M> for BoundedRows<M> {
        fn row_plan(&self) -> Plan<'_, M> {
            Plan {
                query: &self.query,
                bounds: self.bounds,
            }
        }
    }

    // Preserve existing calls through references, Box, Arc and Cow.
    impl<M, D: Deref> Source<M> for D
    where
        D::Target: Source<M>,
    {
        fn row_plan(&self) -> Plan<'_, M> {
            self.deref().row_plan()
        }
    }
}
