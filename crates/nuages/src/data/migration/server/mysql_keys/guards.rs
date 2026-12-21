//! An initial CREATE INDEX can carry a catalog-dependent guard after its
//! stable DDL marker. A reversible DROP archives those 64 digits in the
//! table comment in the same ALTER. Its inverse consumes only this file's
//! entries, even if a later migration has reused the index name.
use super::{BTreeMap, Catalog, Error, Result};
use std::fmt::Write;

#[cfg(test)]
mod tests;

// TABLE_COMMENT is at most 2048 characters. This format is ASCII only.
const MAX_COMMENT: usize = 2048;

pub(super) struct Source {
    migration: usize,
    table_marker: String,
    markers: BTreeMap<String, String>,
}

pub(super) struct Snapshot {
    original: String,
    pub(super) archived: String,
    indexes: BTreeMap<String, String>,
    present: bool,
}

fn hex(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn marker(value: &str) -> bool {
    value.strip_prefix("nuages:").is_some_and(|s| hex(s, 64))
}

fn index(value: &str) -> bool {
    value.strip_prefix("nuages_ix_").is_some_and(|s| hex(s, 32))
}

impl Source {
    pub(super) fn new(migration: usize, table_marker: &str) -> Self {
        Self {
            migration,
            table_marker: table_marker.into(),
            markers: BTreeMap::new(),
        }
    }

    pub(super) fn track(&mut self, name: &str, base: &str) {
        self.markers.insert(name.into(), base.into());
    }

    pub(super) fn capture(&self, table: &str, catalog: &Catalog) -> Result<Snapshot> {
        let invalid = || Error::Schema(format!("unexpected MySQL index guard on {table}"));
        let mut comment = None;
        let mut stamps = BTreeMap::new();
        for fact in catalog.0.iter().filter(|f| f.table == table) {
            if fact.kind == "table" {
                if comment.replace(fact.stamp.as_str()).is_some() {
                    return Err(invalid());
                }
            } else if fact.kind == "index"
                && self.markers.contains_key(&fact.name)
                && let Some(previous) = stamps.insert(fact.name.as_str(), fact.stamp.as_str())
                && previous != fact.stamp
            {
                // Multi-column indexes have one statistics row per column.
                return Err(invalid());
            }
        }
        let actual = comment.ok_or_else(invalid)?;
        let present = !stamps.is_empty();
        if !marker(&self.table_marker)
            || actual.len() > MAX_COMMENT
            || (present && stamps.len() != self.markers.len())
        {
            return Err(invalid());
        }

        // Only accept the generated grammar. Reconstruct the comment from
        // validated pieces rather than interpolating raw catalog text.
        let mut original = self.table_marker.clone();
        let mut guards = BTreeMap::new();
        let mut parts = actual
            .strip_prefix(&self.table_marker)
            .ok_or_else(invalid)?
            .split(':');
        if parts.next() != Some("") {
            return Err(invalid());
        }
        let mut previous = (0, "");
        while let Some(tag) = parts.next() {
            let number = parts.next().ok_or_else(invalid)?;
            let id = number.parse::<usize>().map_err(|_| invalid())?;
            let name = parts.next().ok_or_else(invalid)?;
            let guard = parts.next().ok_or_else(invalid)?;
            if tag != "ix"
                || id == 0
                || id > self.migration
                || number != id.to_string()
                || !index(name)
                || !hex(guard, 64)
                || (id, name) <= previous
            {
                return Err(invalid());
            }
            previous = (id, name);
            if id == self.migration {
                if present || !self.markers.contains_key(name) {
                    return Err(invalid());
                }
                guards.insert(name, guard);
            } else {
                write!(original, ":ix:{id}:{name}:{guard}").map_err(|_| Error::Internal)?;
            }
        }
        for (name, stamp) in stamps {
            let base = &self.markers[name];
            let tail = stamp.strip_prefix(base).ok_or_else(invalid)?;
            if !tail.is_empty() {
                let guard = tail
                    .strip_prefix(':')
                    .filter(|s| hex(s, 64))
                    .ok_or_else(invalid)?;
                guards.insert(name, guard);
            }
        }
        let mut archived = original.clone();
        let mut indexes = BTreeMap::new();
        for (name, guard) in guards {
            let base = &self.markers[name];
            if !index(name) || !marker(base) {
                return Err(invalid());
            }
            write!(archived, ":ix:{}:{name}:{guard}", self.migration)
                .map_err(|_| Error::Internal)?;
            indexes.insert(name.to_owned(), format!("{base}:{guard}"));
        }
        if archived.len() > MAX_COMMENT {
            return Err(Error::Schema(format!(
                "cannot safely drop indexes on {table}: restoring their guards needs a table comment longer than {MAX_COMMENT} characters"
            )));
        }
        Ok(Snapshot {
            original,
            archived,
            indexes,
            present,
        })
    }
}

impl Snapshot {
    pub(super) fn marker(&self, name: &str) -> Option<&str> {
        self.indexes.get(name).map(String::as_str)
    }

    pub(super) fn replacement(&self) -> Option<&str> {
        if self.indexes.is_empty() {
            None
        } else if self.present {
            Some(&self.archived)
        } else {
            Some(&self.original)
        }
    }
}
