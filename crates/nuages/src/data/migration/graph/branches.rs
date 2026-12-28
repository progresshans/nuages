//! Copy immutable migration files. Numerical app positions are local to an
//! installation and never become part of a branch or a merge.
use super::{
    BTreeMap, BTreeSet, BranchPoint, Error, History, MigrationNode, MigrationPoint, Migrations,
    Result, Source,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// A checked, offline import. All needed files and manifest digests are
/// listed. App heads stay separate until an explicit, reviewed join.
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct AppMergeReview {
    pub incoming: Vec<MigrationNode>,
    pub squashes: Vec<BranchPoint>,
    /// Each listed app requires a join of these heads before installation.
    pub joins: BTreeMap<String, Vec<String>>,
    /// Binds all original files on both sides, including squash manifests.
    pub fingerprint: String,
}

impl Migrations {
    /// Copy all of the history or a numbered prefix into a new directory.
    /// Use [Self::branch_at] to branch from one or more app changes.
    pub fn branch_to(
        &self,
        destination: impl AsRef<Path>,
        through: Option<usize>,
    ) -> Result<usize> {
        if let Some(n) = through {
            return self.branch_at(destination, n);
        }
        let history = self.history()?;
        self.copy_history(destination.as_ref(), &history, history.entries.len())
    }

    /// Copy a dependency-closed selection and applicable compact installs.
    /// Returns the number of original migrations, excluding manifests.
    pub fn branch_at(
        &self,
        destination: impl AsRef<Path>,
        through: impl Into<MigrationPoint>,
    ) -> Result<usize> {
        let (history, end) = self.history_at(&through.into(), true)?;
        self.copy_history(destination.as_ref(), &history, end)
    }

    fn copy_history(&self, destination: &Path, history: &History, end: usize) -> Result<usize> {
        if end == 0 {
            return Err(Error::Schema("a branch needs an existing migration".into()));
        }
        let mut files = Vec::new();
        for (entry, checksum) in &history.entries[..end] {
            let name = history.app_id(entry.id).map_or_else(
                || PathBuf::from(format!("{:06}.json", entry.id)),
                |id| id.relative(),
            );
            files.push((name, checksum.as_str()));
        }
        files.extend(
            history
                .branch_squashes(end)
                .map(|(n, sum)| (squash_path(n), sum)),
        );
        copy_checked(&self.path, destination, &files, true)?;
        Ok(end)
    }

    /// Validate both histories and their combined declarations without a DB
    /// or file writes. App identities must agree wherever they overlap.
    pub fn review_app_merge(&self, source: impl AsRef<Path>) -> Result<AppMergeReview> {
        let mut incoming = Self::new(source.as_ref());
        incoming.programs.clone_from(&self.programs);
        let mut remote = incoming.graph_history(false)?;
        let mut local = self.graph_history(false)?;
        let fingerprint = fingerprint(&local, &remote);
        let Some(other) = remote.graph.take() else {
            return Err(Error::Schema(
                "the incoming directory has no app migrations".into(),
            ));
        };
        let mut merged = local.graph.take().map(|g| *g).unwrap_or_else(|| Source {
            base: local.entries.len(),
            ..Source::default()
        });
        let base = merged.base;
        if other.base != base
            || local.entries[..base]
                .iter()
                .zip(&remote.entries)
                .any(|(a, b)| a.1 != b.1)
        {
            return Err(Error::Schema("app branches require the same numbered history. Restore the exact prefix before merging".into()));
        }
        let mut import = BTreeSet::new();
        for (id, file) in other.files {
            if let Some(existing) = merged.files.get(&id) {
                if existing.checksum != file.checksum {
                    return Err(Error::Schema(format!(
                        "app migration {id} differs between branches. Keep deployed files unchanged"
                    )));
                }
            } else {
                import.insert(id.clone());
                merged.files.insert(id, file);
            }
        }
        let retained: BTreeMap<_, _> = local.squashes().collect();
        let mut squashes = Vec::new();
        for (id, checksum) in remote.squashes() {
            match retained.get(&id) {
                Some(old) if *old != checksum => {
                    return Err(Error::Schema(format!(
                        "conflicting squash manifests at {id:06}. Preserve the installation markers on both branches"
                    )));
                }
                Some(_) => {}
                None => squashes.push(BranchPoint {
                    id,
                    checksum: checksum.to_owned(),
                }),
            }
        }
        // Re-run the ordinary dependency and replay checks over the union.
        // A compatible tip alone cannot establish independent edit order.
        local.entries.truncate(base);
        local.latest = local
            .entries
            .last()
            .map(|(m, _)| m.after.clone())
            .unwrap_or_default();
        merged.sort()?;
        merged.compile(&mut local, &|h, f| self.resolve_program(h, &f.operations))?;
        let mut declared = self.schema()?;
        declared.align(&local.latest);
        if declared != local.latest {
            return Err(Error::Schema(
                "combined app history does not match registered storage declarations".into(),
            ));
        }
        let mut incoming = Vec::new();
        for (id, (entry, _)) in merged.order.iter().zip(&local.entries[base..]) {
            if import.contains(id) {
                incoming.push(merged.files[id].preview(entry)?);
            }
        }
        let mut joins = merged.heads();
        joins.retain(|_, heads| heads.len() > 1);
        Ok(AppMergeReview {
            incoming,
            squashes,
            joins,
            fingerprint,
        })
    }

    /// Recheck the exact input histories and publish missing files in
    /// dependency order. A partial copy needs a fresh review before retry.
    pub fn merge_apps_reviewed(
        &self,
        source: impl AsRef<Path>,
        reviewed: &str,
    ) -> Result<Vec<PathBuf>> {
        let source = source.as_ref();
        let review = self.review_app_merge(source)?;
        if review.fingerprint != reviewed {
            return Err(Error::Schema(
                "app merge review changed. Review both histories again".into(),
            ));
        }
        let mut files = Vec::new();
        for node in &review.incoming {
            files.push((node.id.relative(), node.checksum.as_str()));
        }
        for item in &review.squashes {
            files.push((squash_path(item.id), item.checksum.as_str()));
        }
        if !files.is_empty() {
            copy_checked(source, &self.path, &files, false)?;
        }
        Ok(files
            .into_iter()
            .map(|(name, _)| self.path.join(name))
            .collect())
    }
}

fn squash_path(id: usize) -> PathBuf {
    PathBuf::from(format!("squash/{id:06}.json"))
}

fn fingerprint(local: &History, incoming: &History) -> String {
    let mut digest = Sha256::new();
    digest.update(b"nuages-app-merge-v1\n");
    for history in [local, incoming] {
        digest.update(b"history\n");
        for (_, checksum) in &history.entries {
            digest.update(checksum.as_bytes());
        }
        digest.update(b"\nsquashes\n");
        for (_, checksum) in history.squashes() {
            digest.update(checksum.as_bytes());
        }
        digest.update(b"\n");
    }
    hex::encode(digest.finalize())
}

// All names come from validated IDs or generated numbers. Stage independent
// copies on the destination filesystem and verify every checksum before the
// first publication. A hard link from staging never replaces an existing file.
fn copy_checked(
    source: &Path,
    destination: &Path,
    files: &[(PathBuf, &str)],
    new: bool,
) -> Result<()> {
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if parent.starts_with(source.canonicalize()?) {
        return Err(Error::Schema(
            "place the new branch outside the original migrations directory".into(),
        ));
    }
    let stage = tempfile::tempdir_in(&parent)?;
    for (index, (name, checksum)) in files.iter().enumerate() {
        let path = source.join(name);
        if !path.symlink_metadata()?.is_file() {
            return Err(Error::Schema(format!(
                "branch source {} must be a regular file",
                name.display()
            )));
        }
        let bytes = fs::read(&path)?;
        if hex::encode(Sha256::digest(&bytes)) != *checksum {
            return Err(Error::Schema(format!(
                "branch source {} changed during copy",
                name.display()
            )));
        }
        let mut file = fs::File::create_new(stage.path().join(index.to_string()))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    if new || !destination.try_exists()? {
        fs::create_dir(destination)?;
    }
    if !destination.symlink_metadata()?.is_dir() {
        return Err(Error::Schema(
            "expected a regular migrations directory".into(),
        ));
    }
    for (index, (name, _)) in files.iter().enumerate() {
        let mut dir = destination.to_owned();
        for component in name.parent().ok_or(Error::Internal)? {
            dir.push(component);
            if !dir.try_exists()? {
                fs::create_dir(&dir)?;
            }
            if !dir.symlink_metadata()?.is_dir() {
                return Err(Error::Schema(format!(
                    "invalid migration directory {}",
                    dir.display()
                )));
            }
        }
        fs::hard_link(stage.path().join(index.to_string()), destination.join(name))?;
    }
    Ok(())
}
