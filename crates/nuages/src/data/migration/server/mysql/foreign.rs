//! The same InnoDB ALTER changes a FK, its dedicated index and the column
//! comment. Verify the whole relationship, including its target and rule,
//! before marking an interrupted step complete.
use super::super::{Batch, digest};
use super::{Catalog, Error, Result, Step, Target, constraint};
use sqlx::{AssertSqlSafe, MySqlConnection};
use std::collections::BTreeSet;

pub(super) async fn preflight(conn: &mut MySqlConnection, batch: &Batch) -> Result<()> {
    for link in batch.steps.iter().filter_map(Step::added_reference) {
        if let Some(id) = sqlx::query_scalar(AssertSqlSafe(link.probe()))
            .fetch_optional(&mut *conn)
            .await?
        {
            return Err(link.orphan(id));
        }
    }
    Ok(())
}

pub(super) fn marker(
    step: &Step,
    catalog: &Catalog,
    before: &str,
    next: i64,
    completed: bool,
) -> Result<String> {
    let Target::Foreign { link, name } = &step.target else {
        return Err(Error::Internal);
    };
    let invalid = || {
        Error::Schema(format!(
            "unexpected MySQL foreign key or supporting index on {}.{}",
            link.table, link.column
        ))
    };
    let index = constraint(&link.table, &link.column);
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
            "index" => fact.name == index,
            "constraint" | "member" | "foreign" => fact.name == *name,
            _ => false,
        };
        if !affected {
            retained.push(step.retained(fact));
            continue;
        }
        if !present || !found.insert(fact.kind) {
            return Err(invalid());
        }
        let m: serde_json::Value = serde_json::from_str(&fact.detail)?;
        let valid = match fact.kind {
            "index" => {
                m[0] == 1
                    && m[1] == 1
                    && m[2] == link.column
                    && m[3] == "A"
                    && m[4].is_null()
                    && m[5] == "BTREE"
                    && m[6] == "YES"
                    && m[7].is_null()
                    && (!completed || fact.stamp.is_empty())
            }
            "constraint" => m[0] == "FOREIGN KEY" && m[1] == "YES" && m[2].is_null(),
            "member" => {
                m[0] == 1 && m[1] == link.column && m[2] == link.parent && m[3] == "id" && m[4] == 1
            }
            "foreign" => {
                (m[0] == "NO ACTION" || m[0] == "RESTRICT")
                    && m[1] == "RESTRICT"
                    && m[2] == link.parent
                    && m[3] == "PRIMARY"
            }
            _ => false,
        };
        if !valid {
            return Err(invalid());
        }
    }
    if present && found.len() != 4 {
        return Err(invalid());
    }
    let column = column.ok_or_else(invalid)?;
    let guard = digest(&serde_json::to_vec(&(before, retained, column, next))?);
    Ok(format!("{}:{guard}:{next}", step.marker))
}
