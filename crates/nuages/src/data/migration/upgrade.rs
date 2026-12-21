//! Explicit transformations only. A removed column and a similarly named
//! addition never imply a rename. The persisted edits, not the current app,
//! tell a fresh installation how to replay the transition.
use std::collections::{BTreeMap, BTreeSet};

use super::{Change, Model, Schema, Table};
use crate::{Error, Result, data::Kind};
use serde::{Deserialize, Serialize};

/// A decision made once when creating migration history. After reviewing and
/// committing the generated file, use the normal plan/apply/status commands.
pub struct Upgrade {
    model: &'static str,
    edit: Edit,
}

impl Upgrade {
    /// Rename an ordinary text column while preserving its values and rules.
    /// Both arguments are the Rust field names in their respective versions.
    pub fn rename<M: Model>(from: &str, to: &str) -> Self {
        Self {
            model: M::NAME,
            edit: Edit::Rename {
                from: from.into(),
                to: to.into(),
            },
        }
    }

    /// Populate a new required text column for existing rows only. The value
    /// is stored in the migration file and must be safe to commit as source.
    pub fn fill<M: Model>(field: &str, value: &str) -> Self {
        Self {
            model: M::NAME,
            edit: Edit::Fill {
                field: field.into(),
                value: value.into(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Edit {
    Rename { from: String, to: String },
    Fill { field: String, value: String },
}

impl Edit {
    pub fn destination(&self) -> &str {
        match self {
            Self::Rename { to, .. } => to,
            Self::Fill { field, .. } => field,
        }
    }
}

fn invalid(model: &str, reason: &str) -> Error {
    Error::Schema(format!("invalid upgrade for {model}: {reason}"))
}

fn ordinary(table: &Table, name: &str) -> Result<()> {
    let c = table.column(name)?;
    if c.kind != Kind::Text
        || c.unique
        || c.default.is_some()
        || c.target.is_some()
        || table
            .unique
            .iter()
            .chain(&table.indexes)
            .flatten()
            .any(|key| key == name)
    {
        return Err(invalid(
            &table.name,
            "expected a text field outside keys and indexes",
        ));
    }
    Ok(())
}

fn transform(before: &Table, after: &Table, edits: &[Edit]) -> Result<Table> {
    let fail = |reason: &str| invalid(&before.name, reason);
    let mut mapped = before.clone();
    let mut destinations = BTreeSet::new();
    for edit in edits {
        let dest = edit.destination();
        if !destinations.insert(dest)
            || before
                .columns
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(dest))
        {
            return Err(fail("the destination must be a distinct new field"));
        }
        ordinary(after, dest)?;
        match edit {
            Edit::Rename { from, to } => {
                ordinary(before, from)?;
                if after.columns.iter().any(|c| c.name == *from) {
                    return Err(fail("the source of a rename must be removed"));
                }
                let column = mapped
                    .columns
                    .iter_mut()
                    .find(|c| c.name == *from)
                    .ok_or_else(|| fail("a source may only be renamed once"))?;
                column.name = to.clone();
                if column != after.column(to)? {
                    return Err(fail("renaming cannot change the field definition"));
                }
            }
            Edit::Fill { field, value } => {
                let column = after.column(field)?;
                if column.nullable {
                    return Err(fail("a fill requires a new non-null text field"));
                }
                if value.contains('\0') || column.max_len.is_some_and(|n| value.chars().count() > n)
                {
                    return Err(fail("the fill value violates the field constraints"));
                }
                mapped.columns.push(column.clone());
            }
        }
    }
    Ok(mapped)
}

pub(super) fn requested(
    before: &Schema,
    after: &mut Schema,
    upgrades: &[Upgrade],
) -> Result<Vec<Change>> {
    compile(before, after, upgrades.iter().map(|u| (u.model, &u.edit)))
}

pub(super) fn replay(before: &Schema, after: &Schema, changes: &[Change]) -> Result<bool> {
    let mut normalized = after.clone();
    let edits = changes
        .iter()
        .filter_map(|change| match change {
            Change::Transform { model, edits } => {
                Some(edits.iter().map(move |e| (model.as_str(), e)))
            }
            _ => None,
        })
        .flatten();
    let expected = compile(before, &mut normalized, edits)?;
    Ok(normalized == *after
        && expected == changes
        && expected
            .iter()
            .any(|c| matches!(c, Change::Transform { .. })))
}

fn compile<'a>(
    before: &Schema,
    after: &mut Schema,
    edits: impl Iterator<Item = (&'a str, &'a Edit)>,
) -> Result<Vec<Change>> {
    let mut grouped = BTreeMap::new();
    for (model, edit) in edits {
        grouped
            .entry(model)
            .or_insert_with(Vec::new)
            .push(edit.clone());
    }
    let mut projected = before.clone();
    let mut operations = Vec::new();
    for (model, mut edits) in grouped {
        edits.sort();
        let old = before
            .models
            .get(model)
            .ok_or_else(|| invalid(model, "model did not exist"))?;
        let new = after
            .models
            .get(model)
            .ok_or_else(|| invalid(model, "model is not registered"))?;
        let mapped = transform(old, new, &edits)?;
        if mapped.columns.len() != new.columns.len() {
            return Err(invalid(
                model,
                "record other column changes in a separate migration",
            ));
        }
        projected.models.insert(model.into(), mapped);
        operations.push(Change::Transform {
            model: model.into(),
            edits,
        });
    }
    // Align by the mapped names so a rename preserves its original ordinal.
    // The ordinary differ rejects all undeclared changes and constraint edits.
    after.align(&projected);
    operations.extend(after.changes_from(&projected)?);
    Ok(operations)
}
