//! A local checkpoint is a replay hint, never evidence of completion.
//! All row changes commit before the cursor is atomically replaced.
use super::{BackfillPlan, BackfillProgress, BackfillStep, Error, ObjectId, Project, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    path::Path,
};

/// One step of a named backfill. A pass starts at one. A later pass revisits
/// earlier keys that appeared or became pending behind the previous cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct BackfillResume {
    pub pass: u64,
    pub step: BackfillStep,
    /// A full-table reconciliation at the end of a pass only.
    pub progress: Option<BackfillProgress>,
}

impl BackfillResume {
    /// True only if a fresh snapshot found no missing or conflicting values.
    /// Continue dual writes until the cutover, even after this returns true.
    pub fn is_complete(&self) -> bool {
        self.progress.is_some_and(|p| p.is_complete())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    version: u8,
    plan: String,
    target: String,
    pass: u64,
    // None means the previous pass ended. Recheck before deciding to stop.
    next: Option<ObjectId>,
}

fn regular_file(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() => Ok(true),
        Ok(_) => Err(Error::Invalid(
            "expected a regular backfill checkpoint file",
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

impl Checkpoint {
    fn save(&self, directory: &Path, path: &Path) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut temp, self)?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(directory)?.sync_all()?;
        Ok(())
    }
}

impl Project {
    /// Commit at most one [Self::backfill_step], resuming from a named local
    /// checkpoint. Keep `.local/backfills` on a trusted persistent volume.
    /// The lock serializes this name on this filesystem, not across hosts.
    /// Reusing a name with a different plan or database locator is an error.
    ///
    /// Losing a checkpoint or crashing after a commit can revisit a range.
    /// Repeated rows are checked, and only missing values are filled. At the
    /// end of a pass all rows are checked, including late, smaller keys.
    /// Resolve conflicts before continuing. Use [Self::backfill_progress] at
    /// any time, and again after retiring old writers before cutover.
    pub async fn backfill_resume(
        &self,
        plan: &BackfillPlan,
        name: &str,
        limit: u32,
    ) -> Result<BackfillResume> {
        if !name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
        {
            return Err(Error::Invalid("backfill checkpoint name"));
        }
        if limit == 0 {
            return Err(Error::Invalid("backfill limit"));
        }
        let (directory, target) = self.backfill_state()?;
        let lock = directory.join(format!("{name}.lock"));
        regular_file(&lock)?;
        // Lock a separate, stable inode: the state file is replaced on save.
        let guard = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock)?;
        guard.try_lock().map_err(|_| Error::Unavailable)?;
        let path = directory.join(format!("{name}.json"));
        let (pass, after) = if regular_file(&path)? {
            let saved: Checkpoint = serde_json::from_reader(File::open(&path)?)
                .map_err(|_| Error::Invalid("invalid backfill checkpoint"))?;
            if saved.version != 1
                || saved.pass == 0
                || saved.plan != plan.fingerprint()
                || saved.target != target
            {
                return Err(Error::Schema(
                    "backfill checkpoint does not match this plan or database. Review a new plan and use a new checkpoint name".into(),
                ));
            }
            if saved.next.is_some() {
                (saved.pass, saved.next)
            } else {
                let progress = self.backfill_progress(plan).await?;
                if progress.is_complete() || progress.first_mismatch.is_some() {
                    return Ok(BackfillResume {
                        pass: saved.pass,
                        step: BackfillStep {
                            scanned: 0,
                            filled: 0,
                            next: None,
                        },
                        progress: Some(progress),
                    });
                }
                (saved.pass.checked_add(1).ok_or(Error::Storage)?, None)
            }
        } else {
            (1, None)
        };

        let step = self.backfill_step(plan, after, limit).await?;
        Checkpoint {
            version: 1,
            plan: plan.fingerprint().to_owned(),
            target,
            pass,
            next: step.next,
        }.save(&directory, &path).map_err(|_| Error::Schema(
            "the backfill transaction committed but checkpoint storage failed. Check local storage and resume the same plan".into(),
        ))?;
        let progress = if step.next.is_none() {
            Some(self.backfill_progress(plan).await?)
        } else {
            None
        };
        Ok(BackfillResume {
            pass,
            step,
            progress,
        })
    }
}
