//! The same InnoDB ALTER changes a FK, its dedicated index and the column
//! comment. Verify the whole relationship, including its target and rule,
//! before marking an interrupted step complete.
use super::super::{Batch, digest};
use super::{Catalog, Error, Result, Step, Target};
use sqlx::{AssertSqlSafe, MySqlConnection};
use std::collections::BTreeSet;

pub(super) async fn preflight(conn: &mut MySqlConnection, batch: &Batch) -> Result<()> {
    for link in batch.steps.iter().filter_map(Step::added_reference) {
        let orphan = sqlx::query(AssertSqlSafe(link.probe()))
            .fetch_optional(&mut *conn)
            .await?;
        link.verify(orphan.map(crate::db::Row::MySql))?;
    }
    Ok(())
}

pub(super) fn marker(
    step: &Step,
    catalog: &Catalog,
    before: &str,
    next: Option<i64>,
    completed: bool,
) -> Result<String> {
    let Target::Foreign {
        link,
        name,
        index,
        parent_key,
    } = &step.target
    else {
        return Err(Error::Internal);
    };
    let invalid = || {
        Error::Schema(format!(
            "unexpected MySQL foreign key or supporting index on {}.{}",
            link.table, link.column
        ))
    };
    let pairs = link
        .scope
        .iter()
        .map(|(local, remote)| (local.as_str(), remote.as_str()))
        .chain([(link.column.as_str(), "id")])
        .collect::<Vec<_>>();
    // The FK must be present after ADD and before DROP, absent otherwise.
    let present = link.adding == completed;
    let mut found = BTreeSet::new();
    let mut column = None;
    let mut retained = Vec::new();
    for fact in &catalog.0 {
        if fact.table != link.table {
            retained.push(step.retained(fact));
            continue;
        }
        if fact.kind == "column" && fact.name == link.column {
            // Only the comment may differ. Bind type, ordinal, nullability,
            // default and all other column metadata to the marker.
            column = Some(&fact.detail);
            continue;
        }
        let affected = match fact.kind {
            // An explicit model index, including its comment and both
            // positions, stays in the unchanged part of the catalog.
            // Replacement also retains the other FK in full. Each FK is
            // checked against its own parent at its own journal boundary.
            "index" => index.as_ref() == Some(&fact.name),
            "constraint" | "member" | "foreign" => fact.name == *name,
            _ => false,
        };
        if !affected {
            retained.push(step.retained(fact));
            continue;
        }
        let m: serde_json::Value = serde_json::from_str(&fact.detail)?;
        // Both the member and index facts use one-based ordinals. Require
        // exactly one row per position, not just the same set of names.
        let position = match fact.kind {
            "index" => m[1].as_u64().ok_or_else(invalid)?,
            "member" => m[0].as_u64().ok_or_else(invalid)?,
            _ => 0,
        };
        if !present || !found.insert((fact.kind, position)) {
            return Err(invalid());
        }
        let pair = position
            .checked_sub(1)
            .and_then(|p| usize::try_from(p).ok())
            .and_then(|p| pairs.get(p));
        let valid = match fact.kind {
            "index" => {
                m[0] == 1
                    && pair.is_some_and(|&(local, _)| m[2] == local)
                    && m[3] == "A"
                    && m[4].is_null()
                    && m[5] == "BTREE"
                    && m[6] == "YES"
                    && m[7].is_null()
                    && (!completed || fact.stamp.is_empty())
            }
            "constraint" => m[0] == "FOREIGN KEY" && m[1] == "YES" && m[2].is_null(),
            "member" => {
                pair.is_some_and(|&(local, remote)| m[1] == local && m[3] == remote)
                    && m[2] == link.parent
                    && m[4] == 1
            }
            "foreign" => {
                (m[0] == "NO ACTION" || m[0] == "RESTRICT")
                    && m[1] == "RESTRICT"
                    && m[2] == link.parent
                    && m[3] == parent_key.as_str()
            }
            _ => false,
        };
        if !valid {
            return Err(invalid());
        }
    }
    let expected = 2 + pairs.len() * (1 + usize::from(index.is_some()));
    if present && found.len() != expected {
        return Err(invalid());
    }
    let column = column.ok_or_else(invalid)?;
    let guard = digest(&serde_json::to_vec(&(before, retained, column, next))?);
    Ok(step.guard_marker(&guard, next))
}
