//! Offline review of the two real chains and the proposed continuation.
//! No statements, program closures, field defaults or sample values are exposed.
use super::super::{MigrationPreview, RolloutStage};
use super::{Error, History, Migration, Migrations, Result, validate_suffix};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct BranchPoint {
    pub id: usize,
    pub checksum: String,
}

/// The parent edge is identified by checksum. Two different branches can
/// have steps with the same number. A squash is never a second parent.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct BranchStep {
    pub parent: BranchPoint,
    pub checksum: String,
    pub stage: RolloutStage,
    pub migration: MigrationPreview,
}

#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct MergeReview {
    pub common: BranchPoint,
    /// Each side starts just after the common file. An empty side ends at it.
    pub local: Vec<BranchStep>,
    pub incoming: Vec<BranchStep>,
    /// New files would extend the local chain, never the other way round.
    pub append: Vec<BranchStep>,
    /// Set only for a compatible merge, including a no-op.
    pub fingerprint: Option<String>,
    pub conflict: Option<String>,
}

impl BranchStep {
    fn new(migration: Migration, checksum: String) -> Result<Self> {
        let parent = migration.parent.as_ref().ok_or(Error::Internal)?;
        Ok(Self {
            parent: BranchPoint {
                id: parent.id,
                checksum: parent.checksum.clone(),
            },
            checksum,
            stage: migration.rollout_stage()?,
            migration: migration.into_preview()?,
        })
    }
}

fn tail(branch: History, common: usize) -> Result<Vec<BranchStep>> {
    branch
        .entries
        .into_iter()
        .skip(common)
        .map(|(m, checksum)| BranchStep::new(m, checksum))
        .collect()
}

fn fingerprint(local: &History, incoming: &History, files: &[Migration]) -> Result<String> {
    // Bind both validated tips (each binds its ordered prefix) and the
    // exact bytes that would be appended, not the human-readable preview.
    let mut digest = Sha256::new();
    digest.update(b"nuages-ordered-merge-v1");
    for branch in [local, incoming] {
        digest.update(branch.previous().ok_or(Error::Internal)?.checksum);
    }
    for file in files {
        digest.update(Sha256::digest(file.encoded()?));
    }
    Ok(hex::encode(digest.finalize()))
}

impl Migrations {
    /// Compare two checked migration directories against the combined app.
    /// A structurally valid but incompatible pair returns a conflict with
    /// both tails. A damaged chain or no common prefix returns an error.
    /// This does not inspect the database or infer which branch is installed.
    pub fn review_merge(&self, source: impl AsRef<Path>) -> Result<MergeReview> {
        let (local, incoming, common, text) = self.branch_pair(source.as_ref())?;
        let base = BranchPoint {
            id: common,
            checksum: local.entries[common - 1].1.clone(),
        };
        let result = validate_suffix(&local, common, "Local")
            .and_then(|_| validate_suffix(&incoming, common, "Incoming"))
            .and_then(|_| self.ordered_files(&local, &incoming, common, text));
        let mut append = Vec::new();
        let (fingerprint, conflict) = match result {
            Ok((_, files)) => {
                let checked = fingerprint(&local, &incoming, &files)?;
                for m in files {
                    let checksum = hex::encode(Sha256::digest(m.encoded()?));
                    append.push(BranchStep::new(m, checksum)?);
                }
                (Some(checked), None)
            }
            Err(Error::Schema(reason)) => (None, Some(reason)),
            Err(error) => return Err(error),
        };
        Ok(MergeReview {
            common: base,
            local: tail(local, common)?,
            incoming: tail(incoming, common)?,
            append,
            fingerprint,
            conflict,
        })
    }

    /// Replan from freshly checked files. Reject a stale review before
    /// appending anything. After an interruption review the remaining suffix.
    pub fn merge_reviewed(&self, source: impl AsRef<Path>, reviewed: &str) -> Result<Vec<PathBuf>> {
        let (local, incoming, common, text) = self.branches(source.as_ref())?;
        let (_, files) = self.ordered_files(&local, &incoming, common, text)?;
        if fingerprint(&local, &incoming, &files)? != reviewed {
            return Err(Error::Schema(
                "migration merge review changed. Review the two branches again".into(),
            ));
        }
        files.iter().map(|file| self.append(file)).collect()
    }
}
