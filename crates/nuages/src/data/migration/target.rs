//! A target selects a prefix of the validated history. Never truncate files or
//! the inspection catalog: we still need to detect newer installed revisions.
use super::{Error, Migrations, Result};
use std::ops::Range;

impl Migrations {
    pub(crate) fn through(&self, version: usize) -> Result<(Self, bool)> {
        let history = self.history()?;
        history.numbered_target(version)?;
        let count = history.entries.len();
        if version > count {
            return Err(unknown(version, count));
        }
        let mut selected = self.clone();
        selected.target = Some(version);
        Ok((selected, version == count))
    }
}

fn unknown(target: usize, latest: usize) -> Error {
    Error::Schema(format!(
        "unknown migration target {target}, latest migration is {latest}"
    ))
}

/// Zero-based indexes to run, in ascending order. Callers reversing the
/// range validate every inverse first and execute highest ID first.
pub(super) fn steps(
    current: usize,
    latest: usize,
    target: Option<usize>,
    reverse: bool,
) -> Result<Range<usize>> {
    if current > latest {
        return Err(Error::Schema(
            "installed migration is newer than the available history".into(),
        ));
    }
    let target = match target {
        Some(n) if n > latest => return Err(unknown(n, latest)),
        Some(n) => n,
        None if reverse => current
            .checked_sub(1)
            .ok_or_else(|| Error::Schema("no applied migration to revert".into()))?,
        None => latest,
    };
    match (reverse, target.cmp(&current)) {
        (true, std::cmp::Ordering::Greater) => Err(Error::Schema(format!(
            "target {target} is ahead of {current}, use migrations apply"
        ))),
        (false, std::cmp::Ordering::Less) => Err(Error::Schema(format!(
            "target {target} is behind {current}, use migrations revert"
        ))),
        (true, _) => Ok(target..current),
        (false, _) => Ok(current..target),
    }
}

#[cfg(test)]
#[path = "target_tests.rs"]
pub(super) mod tests;
