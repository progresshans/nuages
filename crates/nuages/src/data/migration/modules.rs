//! A historical SQL snapshot is immutable. A versioned built-in is a
//! reference to a reviewed definition shipped with the framework.
use super::{Change, Error, Migrations, Result};
use crate::{db::Dialect, tasks};
use serde::{Deserialize, Serialize};

const TASKS: &str = "tasks";
const TASK_INDEXES: [&str; 2] = [
    "CREATE INDEX nuages_task_created ON nuages_task(created_at, id)",
    "CREATE INDEX nuages_task_status_created ON nuages_task(status, created_at, id)",
];

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Module {
    // Keep old snapshots as strings, including in the next file's before state.
    Sql(String),
    Builtin { version: u32 },
}

impl Migrations {
    pub(crate) fn task_queue(mut self) -> Self {
        self.modules
            .push((TASKS.into(), Module::Builtin { version: 2 }));
        self
    }
}

impl Module {
    pub(super) fn legacy(&self) -> Option<&str> {
        match self {
            Self::Sql(sql) => Some(sql),
            Self::Builtin { .. } => None,
        }
    }

    // Both installation and upgrades get the same new objects, in the
    // same order. The base task DDL and its engine checksums stay frozen.
    pub(super) fn ddl(&self, name: &str, dialect: Dialect) -> Result<Vec<String>> {
        let base = match self {
            Self::Sql(sql) => sql.as_str(),
            Self::Builtin { version: 2 } if name == TASKS => tasks::SCHEMA,
            Self::Builtin { version } => {
                return Err(Error::Schema(format!(
                    "unsupported module {name} version {version}"
                )));
            }
        };
        let mut statements: Vec<_> = match dialect {
            Dialect::Sqlite => base
                .split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            #[cfg(any(feature = "postgres", feature = "mysql"))]
            _ => crate::db::module_ddl(dialect, name, base)?,
            #[cfg(not(any(feature = "postgres", feature = "mysql")))]
            _ => return Err(Error::Internal),
        };
        if matches!(self, Self::Builtin { .. }) {
            statements.extend(TASK_INDEXES.map(str::to_owned));
        }
        Ok(statements)
    }

    pub(super) fn transition(&self, name: &str, old: &Self) -> Result<Change> {
        if name == TASKS
            && old.legacy() == Some(tasks::SCHEMA.trim())
            && matches!(self, Self::Builtin { version: 2 })
        {
            return Ok(Change::UpgradeModule {
                name: name.into(),
                from: 1,
                to: 2,
            });
        }
        Err(Error::Schema(format!(
            "changing an existing module ({name}) needs an explicit migration"
        )))
    }
}

pub(super) fn upgrade(name: &str, from: u32, to: u32) -> Result<Vec<String>> {
    if (name, from, to) != (TASKS, 1, 2) {
        return Err(Error::Schema(format!(
            "unsupported module {name} upgrade {from} to {to}"
        )));
    }
    Ok(TASK_INDEXES.map(str::to_owned).into())
}
