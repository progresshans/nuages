//! A storage rename has exactly one source and one destination. Derive every
//! inbound reference from the old snapshot, including self references. The
//! same comparison is used for authoring and replay, without application code.
use super::{Change, Schema};
use crate::{Error, Result};

fn project(before: &Schema, after: &Schema, from: &str, to: &str) -> Result<Schema> {
    let mut expected = before.clone();
    let mut table = expected
        .models
        .remove(from)
        .ok_or_else(|| Error::Schema(format!("no stored model named {from}")))?;
    let destination = after
        .models
        .get(to)
        .ok_or_else(|| Error::Schema(format!("unregistered destination model {to}")))?;
    if expected.models.contains_key(to) {
        return Err(Error::Schema(format!("the model {to} already exists")));
    }
    let old = std::mem::replace(&mut table.name, destination.name.clone());
    let new = &destination.name;
    if old == *new && from == to {
        return Err(Error::Schema(format!(
            "no model or table rename for {from}"
        )));
    }
    if old != *new && old.eq_ignore_ascii_case(new) {
        return Err(Error::Schema(
            "use an intermediate name for a case-only table rename".into(),
        ));
    }
    expected.models.insert(to.to_owned(), table);
    if old != *new {
        for table in expected.models.values_mut() {
            for column in &mut table.columns {
                if column.target.as_ref() == Some(&old) {
                    column.target = Some(new.clone());
                }
            }
        }
    }
    Ok(expected)
}

pub(super) fn requested(
    before: &Schema,
    after: &mut Schema,
    from: &str,
    to: &str,
) -> Result<Vec<Change>> {
    let expected = project(before, after, from, to)?;
    after.align(&expected);
    if expected != *after {
        return Err(Error::Schema(format!(
            "renaming {from} to {to} must preserve every column, relationship and rule. Record unrelated changes separately"
        )));
    }
    Ok(vec![Change::RenameModel {
        from: from.into(),
        to: to.into(),
    }])
}

pub(super) fn replay(before: &Schema, after: &Schema, changes: &[Change]) -> Result<bool> {
    let [Change::RenameModel { from, to }] = changes else {
        return Ok(false);
    };
    Ok(project(before, after, from, to)? == *after)
}
