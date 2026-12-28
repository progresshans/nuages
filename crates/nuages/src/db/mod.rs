//! Driver-specific execution stays inside the application. The query layer
//! supplies SQL structure and bound values separately. Migrations use the
//! concrete connection so each engine can own its DDL and recovery protocol.
mod connection;
#[cfg(any(feature = "postgres", feature = "mysql"))]
mod ddl;
mod row;
mod statement;
pub use statement::{PlanNode, QueryPlan};

pub use connection::Database;
pub(crate) use connection::{Conn, Open, Pool, Tx};
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) use ddl::module_ddl;
pub(crate) use row::Row;
pub(crate) use statement::{Borrowed, Param, Statement, query, query_as, query_scalar};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum TxMode {
    Read,
    Write,
    Snapshot,
}

/// How a locking read should handle rows already locked by another writer.
/// Only PostgreSQL and MySQL offer nonblocking row locks. SQLite reserves
/// the writer for the whole transaction when it begins.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LockMode {
    /// Wait under the transaction's existing deadline and driver settings.
    Wait,
    /// Return [crate::Error::LockBusy] on a conflicting row lock.
    NoWait,
    /// Ignore locked rows. Use for work queues, never as an inventory total.
    SkipLocked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(dead_code)] // All dialects exist even in a single-driver build.
pub(crate) enum Dialect {
    Sqlite,
    Postgres,
    MySql,
}

impl Dialect {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
        }
    }

    pub(crate) fn now(self) -> &'static str {
        match self {
            Self::Sqlite => "unixepoch()",
            Self::Postgres => "CAST(FLOOR(EXTRACT(EPOCH FROM clock_timestamp())) AS BIGINT)",
            Self::MySql => "CAST(UNIX_TIMESTAMP() AS SIGNED)",
        }
    }

    pub(crate) fn for_update(self) -> &'static str {
        match self {
            Self::Sqlite => "",
            Self::Postgres | Self::MySql => " FOR UPDATE",
        }
    }

    pub(crate) fn lock_clause(self, mode: LockMode) -> crate::Result<&'static str> {
        match mode {
            LockMode::Wait => Ok(self.for_update()),
            _ if self == Self::Sqlite => Err(crate::Error::UnsupportedLock),
            LockMode::NoWait => Ok(" FOR UPDATE NOWAIT"),
            LockMode::SkipLocked => Ok(" FOR UPDATE SKIP LOCKED"),
        }
    }
}

/// Internal marker carried through driver-level query paths. The public
/// error never incorporates the driver's own configuration or credentials.
#[derive(Debug, thiserror::Error)]
#[error(
    "cannot open a second connection inside atomic or run; use model operations on the current connection"
)]
pub(crate) struct NestedLease;

fn check_lease() -> std::result::Result<(), sqlx::Error> {
    if crate::data::current::active() {
        return Err(sqlx::Error::Configuration(Box::new(NestedLease)));
    }
    Ok(())
}
