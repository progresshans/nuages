//! File names selected from a trusted manifest. No I/O in request binding.
use super::{Error, FilePath, Result};
use std::{path::Path, sync::Arc};

/// An application-owned snapshot of selectable files. Cloning the list
/// shares the same immutable names. It never stores a filesystem root.
#[derive(Clone)]
pub struct FileChoices(Arc<[FilePath]>);

impl FileChoices {
    /// Use regular files immediately under a trusted directory. Ignore
    /// directories, symlinks and dotfiles. Report I/O and encoding errors
    /// to the caller instead of installing a partial selector.
    pub fn read_dir(root: impl AsRef<Path>) -> Result<Self> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let file = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::Invalid("file name encoding"))?;
            if !file.starts_with('.') {
                names.push(FilePath::try_from(file)?);
            }
        }
        Ok(Self::new(names))
    }
    /// Accept a manifest supplied by the application or a storage adapter.
    pub fn new(paths: impl IntoIterator<Item = FilePath>) -> Self {
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort();
        paths.dedup();
        Self(paths.into())
    }
    pub fn matching(&self, mut include: impl FnMut(&FilePath) -> bool) -> Self {
        Self::new(self.0.iter().filter(|path| include(path)).cloned())
    }
    pub fn paths(&self) -> &[FilePath] {
        &self.0
    }
    pub fn contains(&self, path: &FilePath) -> bool {
        self.0.binary_search(path).is_ok()
    }
}

pub(super) fn valid(value: &str) -> bool {
    !value.contains(['\\', ':'])
        && !value.chars().any(char::is_control)
        && value
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && part.trim() == part)
}
