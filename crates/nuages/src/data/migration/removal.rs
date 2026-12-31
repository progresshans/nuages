//! One confirmed loss per history file. Never infer a drop from an absent
//! declaration. Replay accepts only that exact subtraction from the predecessor.
use super::{Change, Schema};
use crate::{Error, Result, data::Kind};

#[cfg(test)]
pub(super) mod tests;

pub(super) fn requested(
    before: &Schema,
    after: &mut Schema,
    model: &str,
    field: Option<&str>,
) -> Result<Vec<Change>> {
    let change = if let Some(field) = field {
        let source = before
            .models
            .get(model)
            .ok_or_else(|| Error::Schema(format!("no stored model named {model}")))?;
        // Rust reference fields get an _id suffix in storage. Don't accept
        // ambiguous spellings or let a removed field target a different one.
        let mut matches = source.columns.iter().filter(|c| {
            if c.kind.is_ref() {
                c.name.strip_suffix("_id") == Some(field)
            } else {
                c.name == field
            }
        });
        let column = matches
            .next()
            .filter(|_| matches.next().is_none())
            .ok_or_else(|| Error::Schema(format!("expected one old Rust field {model}.{field}")))?;
        Change::DropColumn {
            model: model.into(),
            column: column.name.clone(),
        }
    } else {
        Change::DropTable {
            model: model.into(),
        }
    };
    after.align(before);
    if !replay(before, after, std::slice::from_ref(&change))? {
        return Err(Error::Schema(format!(
            "remove exactly the specified object on {model}. Record unrelated changes separately"
        )));
    }
    Ok(vec![change])
}

pub(super) fn replay(before: &Schema, after: &Schema, changes: &[Change]) -> Result<bool> {
    let mut expected = before.clone();
    match changes {
        [Change::DropTable { model }] => {
            let removed = expected
                .models
                .remove(model)
                .ok_or_else(|| Error::Schema(format!("no stored model named {model}")))?;
            for (name, table) in &expected.models {
                if let Some(link) = table
                    .columns
                    .iter()
                    .find(|c| c.target.as_ref() == Some(&removed.name))
                {
                    return Err(Error::Schema(format!(
                        "remove the reference from {name}.{} before dropping {model}",
                        link.name
                    )));
                }
            }
        }
        [Change::DropColumn { model, column }] => {
            let table = expected
                .models
                .get_mut(model)
                .ok_or_else(|| Error::Schema(format!("no stored model named {model}")))?;
            let old = table.column(column)?;
            if old.kind.is_key()
                || table.primary.contains(column)
                || old.kind == Kind::Revision
                || table.scope.as_ref() == Some(column)
            {
                return Err(Error::Schema(format!(
                    "cannot drop a primary key, scope or revision on {model}.{column}"
                )));
            }
            if table
                .indexes
                .iter()
                .chain(&table.unique)
                .any(|key| key.contains(column))
                || table.conditional_uses(column)
                || table.checks.iter().any(|check| check.uses(column))
            {
                return Err(Error::Schema(format!(
                    "remove or replace indexes, unique keys and checks on {model}.{column} in a separate migration first"
                )));
            }
            table.columns.retain(|c| c.name != *column);
        }
        _ => return Ok(false),
    }
    Ok(expected == *after)
}
