//! Server history binds both the portable file and the exact target plan.
//! Catalog fingerprints cover definitions only, never row data or the current
//! value of an identity / AUTO_INCREMENT counter.
#[cfg(feature = "mysql")]
mod mysql;
mod plan;
#[cfg(feature = "postgres")]
mod postgres;

#[cfg(test)]
mod tests;

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

use super::{HISTORY, Migrations};
use crate::{Error, Result, db::Dialect};
#[cfg(feature = "mysql")]
use plan::Step;
use plan::{Plan, Target};

const HISTORY_COLUMNS: &str = "CREATE TABLE nuages_migrations (
    id BIGINT PRIMARY KEY,
    checksum VARCHAR(64) NOT NULL,
    ddl_checksum VARCHAR(64) NOT NULL,
    status VARCHAR(16) NOT NULL,
    completed_steps BIGINT NOT NULL,
    catalog_checksum VARCHAR(64) NOT NULL,
    applied_at BIGINT
)";
const READ_HISTORY: &str =
    "SELECT id, checksum, ddl_checksum, status, completed_steps, catalog_checksum
    FROM nuages_migrations ORDER BY id";

type Record = (i64, String, String, String, i64, String);

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Fact {
    table: String,
    kind: &'static str,
    name: String,
    stamp: String,
    detail: String,
}

#[derive(Default)]
struct Catalog(BTreeSet<Fact>);

impl Catalog {
    fn has_history(&self) -> bool {
        self.0
            .iter()
            .any(|f| f.table == HISTORY && f.kind == "table")
    }

    fn hash(&self) -> Result<String> {
        Ok(digest(&serde_json::to_vec(&self.0)?))
    }
}

#[derive(Default)]
struct State {
    installed: bool,
    applied: usize,
    running: bool,
    recorded: usize,
    observed: usize,
}

fn mismatch(id: i64, reason: &str) -> Error {
    Error::Schema(format!(
        "migration {id}: {reason}. Inspect the database and restore the recorded definition before retrying"
    ))
}

fn ddl_error(id: i64, index: usize, err: sqlx::Error) -> Error {
    match err {
        sqlx::Error::Database(db) => Error::Schema(format!(
            "migration {id}, step {} failed (database code {})",
            index + 1,
            db.code().as_deref().unwrap_or("unknown")
        )),
        other => other.into(),
    }
}

impl Plan {
    fn history_ddl(&self) -> String {
        if self.dialect == Dialect::MySql {
            format!(
                "{HISTORY_COLUMNS} ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin COMMENT 'nuages:history:1'"
            )
        } else {
            HISTORY_COLUMNS.into()
        }
    }

    fn state(&self, records: &[Record], catalog: &Catalog) -> Result<State> {
        let mut state = State {
            installed: catalog.has_history(),
            ..Default::default()
        };
        if records.is_empty() {
            if catalog.0.iter().any(|f| f.table != HISTORY)
                || (state.installed && self.dialect != Dialect::MySql)
            {
                return Err(mismatch(
                    1,
                    "managed objects exist without matching history",
                ));
            }
            // MySQL may have stopped just after creating the history table.
            return Ok(state);
        }
        for (i, (id, checksum, ddl, status, steps, _)) in records.iter().enumerate() {
            let batch = self
                .batches
                .get(i)
                .ok_or_else(|| mismatch(*id, "missing file"))?;
            if batch.id != *id || batch.checksum != *checksum || batch.ddl_checksum != *ddl {
                return Err(mismatch(*id, "file or generated SQL checksum mismatch"));
            }
            let count = usize::try_from(*steps).map_err(|_| mismatch(*id, "invalid step count"))?;
            match status.as_str() {
                "applied" if count == batch.steps.len() => state.applied += 1,
                "applying"
                    if self.dialect == Dialect::MySql
                        && i + 1 == records.len()
                        && count < batch.steps.len() =>
                {
                    state.running = true;
                    state.recorded = count;
                    state.observed = count;
                }
                _ => return Err(mismatch(*id, "invalid migration state or step count")),
            }
        }
        let Some((id, _, _, _, _, recorded_hash)) = records.last() else {
            return Err(Error::Internal);
        };
        if catalog.hash()? != *recorded_hash {
            // A MySQL DDL statement and the following journal update cannot
            // share a transaction. Only one unrecorded step can be present.
            #[cfg(feature = "mysql")]
            if state.running {
                let step = &self.batches[state.applied].steps[state.recorded];
                if step.completed(catalog, recorded_hash)? {
                    state.observed += 1;
                    return Ok(state);
                }
            }
            return Err(mismatch(*id, "schema drift or incomplete DDL"));
        }
        Ok(state)
    }

    fn check(&self, state: &State) -> Result<()> {
        if state.applied != self.batches.len() {
            return Err(Error::Schema(
                "pending or interrupted migrations, run migrations plan and apply".into(),
            ));
        }
        Ok(())
    }

    fn status(&self, state: &State) -> String {
        let mut text = String::new();
        for (i, batch) in self.batches.iter().enumerate() {
            let status = if i < state.applied {
                "applied".into()
            } else if i == state.applied && state.running {
                format!(
                    "applying (recorded={}, observed={}/{}, run apply to resume)",
                    state.recorded,
                    state.observed,
                    batch.steps.len()
                )
            } else {
                "pending".into()
            };
            text.push_str(&format!("{:06} {status} {}\n", batch.id, batch.checksum));
        }
        text
    }

    fn plan(&self, state: &State) -> String {
        if state.applied == self.batches.len() {
            return "No pending migrations.".into();
        }
        let mut text = if self.dialect == Dialect::Postgres {
            String::from(
                "PostgreSQL transaction with advisory lock. DDL may acquire exclusive table locks.\n",
            )
        } else {
            String::from(
                "MySQL session lock. InnoDB DDL commits implicitly and may rebuild or lock a table.\n",
            )
        };
        text.push_str("Back up before applying. No automatic reversal after commit.\n");
        if !state.installed {
            text.push_str(&format!("{};\n", self.history_ddl()));
        }
        for (i, batch) in self.batches.iter().enumerate().skip(state.applied) {
            text.push_str(&format!("-- {:06}\n", batch.id));
            let skip = if i == state.applied {
                state.observed
            } else {
                0
            };
            if i == state.applied && state.running {
                text.push_str(&format!(
                    "-- Resume after {skip} verified step(s), {} recorded.\n",
                    state.recorded
                ));
            }
            for step in &batch.steps[skip..] {
                if self.dialect == Dialect::MySql && matches!(step.target, Target::Transform { .. })
                {
                    text.push_str("-- Preserve current AUTO_INCREMENT and stamp the verified catalog at apply time.\n");
                }
                if let Some((_, _, value)) = step.backfill(self.dialect) {
                    text.push_str(&format!(
                        "-- Bind {:?} to update and verify existing rows\n",
                        value
                    ));
                }
                for statement in step.statements(self.dialect) {
                    text.push_str(&statement);
                    text.push_str(";\n");
                }
            }
        }
        text
    }
}
