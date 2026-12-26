//! Driver-specific execution stays inside the application. The query layer
//! supplies SQL structure and bound values separately. Migrations use the
//! concrete connection so each engine can own its DDL and recovery protocol.
mod connection;
#[cfg(any(feature = "postgres", feature = "mysql"))]
mod ddl;
mod row;
mod statement;

pub use connection::Database;
pub(crate) use connection::{Conn, Open, Pool, Tx};
#[cfg(any(feature = "postgres", feature = "mysql"))]
pub(crate) use ddl::module_ddl;
pub(crate) use row::Row;
pub(crate) use statement::{Borrowed, Statement, query, query_as, query_scalar};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum TxMode {
    Read,
    Write,
    Snapshot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(dead_code)] // All dialects exist even in a single-driver build.
pub(crate) enum Dialect {
    Sqlite,
    Postgres,
    MySql,
}

impl Dialect {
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
}
