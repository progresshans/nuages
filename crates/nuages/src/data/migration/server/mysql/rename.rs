//! An InnoDB rename preserves the column definition, every key member and
//! supporting index, and the original FK constraint name. Project just the
//! name changes onto the verified predecessor and bind that complete result
//! to the same DDL comment as the rename.
use super::super::digest;
use super::{Catalog, Edit, Error, Kind, Result, Step, Target, check_matches, constraint};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn marker(
    step: &Step,
    catalog: &Catalog,
    before: &str,
    next: Option<i64>,
    completed: bool,
) -> Result<String> {
    let Target::Transform {
        edit: Edit::Rename { from, to },
        renamed_indexes,
        column,
        ..
    } = &step.target
    else {
        return Err(Error::Internal);
    };
    let invalid = || {
        Error::Schema(format!(
            "unexpected MySQL rename state on {}.{from}",
            step.table
        ))
    };
    let current = if completed { to } else { from };
    let check_name = constraint(&step.table, current);
    let mut seen = BTreeSet::new();
    let mut found = false;
    let mut checked = false;
    let mut projected = BTreeSet::new();
    for fact in &catalog.0 {
        let mut f = step.retained(fact);
        if f.table == step.table {
            let mut metadata: Value = serde_json::from_str(&f.detail)?;
            if f.kind == "column" && (f.name == *from || f.name == *to) {
                if f.name != *current || found {
                    return Err(invalid());
                }
                found = true;
                let column = f.to_mut();
                column.name.clone_from(to);
                // The current DDL comment itself cannot be part of its proof.
                column.stamp.clear();
            }
            if f.kind == "constraint" && f.name == check_name && metadata[0] == "CHECK" {
                let mut expected = column.clone();
                expected.name.clone_from(current);
                if metadata[1] != "YES"
                    || !metadata[2]
                        .as_str()
                        .is_some_and(|s| check_matches(&expected, s))
                {
                    return Err(invalid());
                }
                checked = true;
                continue;
            }
            // Only UNIQUE constraint names follow RENAME INDEX. FK metadata
            // may have the old index name, even after an earlier index edit.
            let follows_index = match f.kind {
                "index" => true,
                "constraint" => metadata[0] == "UNIQUE",
                "member" => metadata[2].is_null(),
                _ => false,
            };
            if follows_index {
                for (old, new) in renamed_indexes {
                    if f.name == *if completed { new } else { old } {
                        if f.kind == "index" {
                            seen.insert(new);
                        }
                        f.to_mut().name.clone_from(new);
                        break;
                    }
                }
            }
            // Index and constraint member ordinals, expressions, parent
            // fields, delete rules and comments all remain in the proof.
            let member = match f.kind {
                "member" => Some(1),
                "index" => Some(2),
                _ => None,
            };
            if let Some(i) = member
                && metadata[i] == current.as_str()
            {
                metadata[i] = Value::String(to.clone());
                f.to_mut().detail = metadata.to_string();
            }
        }
        if !projected.insert(f) {
            return Err(invalid());
        }
    }
    let has_check = match column.kind {
        Kind::Ref | Kind::UuidRef | Kind::Document | Kind::Binary | Kind::Float => false,
        Kind::Integer => column.min.is_some(),
        _ => true,
    };
    if !found || checked != has_check || seen.len() != renamed_indexes.len() {
        return Err(invalid());
    }
    let guard = digest(&serde_json::to_vec(&(before, projected, next))?);
    Ok(step.guard_marker(&guard, next))
}
