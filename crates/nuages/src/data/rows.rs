//! Final bounds apply only to ordered model reads. In particular, never
//! coerce a limited query back to an unlimited write or aggregate target.
use super::{Model, Query};
use crate::db::{Dialect, Statement};
use std::ops::Deref;

/// A read-only range over a model query. Use [super::Transaction::all],
/// [super::Transaction::stream] or [super::Transaction::preview_all].
/// Set filters and ordering on the query before choosing the range.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// fn cannot_ignore_limit<M: Model>(query: Query<M>) {
///     let _: &Query<M> = &query.limit(3);
/// }
/// ```
#[must_use]
pub struct BoundedRows<M> {
    query: Query<M>,
    bounds: Bounds,
}

impl<M> Clone for BoundedRows<M> {
    fn clone(&self) -> Self {
        Self {
            query: self.query.clone(),
            bounds: self.bounds,
        }
    }
}

impl<M: Model> Query<M> {
    /// Return at most `count` rows, with no page lookahead. Zero selects no rows.
    pub fn limit(self, count: u32) -> BoundedRows<M> {
        BoundedRows::new(self).limit(count)
    }

    /// Skip the first `count` ordered rows. Without a limit, read the rest.
    pub fn offset(self, count: u32) -> BoundedRows<M> {
        BoundedRows::new(self).offset(count)
    }
}

impl<M> BoundedRows<M> {
    fn new(query: Query<M>) -> Self {
        Self {
            query,
            bounds: Bounds::default(),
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
pub(super) struct Bounds {
    limit: Option<u32>,
    offset: Option<u32>,
}

impl Bounds {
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

/// Inputs for reading complete model rows, either a [Query] or [BoundedRows].
/// The transaction checks the underlying query before applying the bounds.
pub trait ModelRows<M: Model>: sealed::Source<M> {}
impl<M: Model, T: sealed::Source<M>> ModelRows<M> for T {}

// Keep the underlying query private, including for generic ModelRows callers.
pub struct Plan<'a, M> {
    pub(super) query: &'a Query<M>,
    pub(super) bounds: Bounds,
}

mod sealed {
    use super::*;

    pub trait Source<M> {
        fn row_plan(&self) -> Plan<'_, M>;
    }

    impl<M> Source<M> for Query<M> {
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
