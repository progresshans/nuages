//! A logical rename does not mutate permissions during DDL. An operator
//! chooses the recorded mapping after deploying the new schema offline.
use super::{Error, Open, Project, Result};
use crate::db::TxMode;

/// A count of permission assignments, not users. Each group or direct
/// assignment is counted once per CRUD operation. No member identities or
/// group names are included. A repeated successful transfer is a no-op.
#[derive(Debug, serde::Serialize)]
#[non_exhaustive]
pub struct GrantRename {
    pub migration: usize,
    pub from: String,
    pub to: String,
    /// Assignments to individual accounts on the original model.
    pub direct_grants: usize,
    /// Assignments to ordinary groups on the original model.
    pub group_grants: usize,
    /// Existing destination assignments before this operation.
    pub destination_grants: usize,
    /// Both names have grants. Resolve this manually before retrying.
    pub conflict: bool,
    /// True only when this invocation committed a non-empty change.
    pub applied: bool,
}

impl Project {
    /// Inspect the installed model rename and the two sets of grants without
    /// writing any data, starting the app or running a migration.
    pub async fn preview_grant_rename(&self, from: &str, to: &str) -> Result<GrantRename> {
        self.transfer_grants(from, to, false).await
    }

    /// Transfer just the four built-in CRUD permission names to a renamed
    /// staff model in one transaction. Stop writers and back up first.
    /// Never merge existing grants or rewrite an audit or migration record.
    /// Use [Self::preview_grant_rename] to inspect the scope before applying.
    pub async fn rename_grants(&self, from: &str, to: &str) -> Result<GrantRename> {
        self.transfer_grants(from, to, true).await
    }

    async fn transfer_grants(&self, from: &str, to: &str, apply: bool) -> Result<GrantRename> {
        let accounts = self
            .accounts
            .as_ref()
            .ok_or(Error::Invalid("accounts required"))?;
        if from == to || !self.models.get(to).is_some_and(|m| m.staff_permissions) {
            return Err(Error::Schema(
                "expected two distinct model names and a mounted destination with staff CRUD permissions".into(),
            ));
        }
        // Neither mode creates a missing database or changes its journal mode.
        let pool = self
            .connect(if apply { Open::Adopt } else { Open::Catalog })
            .await?;
        let result = async {
            pool.migrate(&self.migrations, "check").await?;
            self.account_identities(&pool, false).await?;
            let mut tx = if apply {
                pool.begin_write().await?
            } else {
                pool.begin_with(TxMode::Snapshot, None).await?
            };
            let migration = self
                .migrations
                .grant_rename_record(&mut tx, from, to, apply)
                .await?;
            accounts
                .transfer_grants(tx, migration, from, to, apply)
                .await
        }
        .await;
        pool.close().await;
        result
    }
}
