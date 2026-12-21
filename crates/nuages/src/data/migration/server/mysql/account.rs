//! InnoDB commits ALTER TABLE outside the journal transaction. Each stage
//! stamps the live next key and unaffected catalog onto the application
//! column. The original index and composite uniqueness must survive intact.
use super::super::{Batch, digest, plan::Phase};
use super::{Catalog, Error, Result, Step, Target};
use serde_json::Value;
use sqlx::{AssertSqlSafe, MySqlConnection};

// Only untouched references are still typed as integers. A resumed batch
// can contain already-converted rows in another table or column.
pub(super) async fn preflight(
    conn: &mut MySqlConnection,
    batch: &Batch,
    observed: usize,
) -> Result<()> {
    for step in batch.steps.iter().skip(observed) {
        if let Some(probe) = step.account_probe() {
            let mismatch = sqlx::query(AssertSqlSafe(probe))
                .fetch_optional(&mut *conn)
                .await?;
            step.verify_copy(batch.id, mismatch.map(crate::db::Row::MySql))?;
        }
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
    let Target::Account(op) = &step.target else {
        return Err(Error::Internal);
    };
    let invalid = || {
        Error::Schema(format!(
            "unexpected UUID account conversion state on {}.{}",
            step.table, op.column
        ))
    };
    let phase = match op.phase {
        Phase::Detach => 0,
        Phase::Convert => 1,
        Phase::Attach => 2,
    } + usize::from(completed);
    let parent = match phase {
        0 => Some(&op.principal),
        3 => Some(&op.public),
        _ => None,
    };
    let uuid = phase >= 2;
    let mut retained = Vec::new();
    let mut owner = None;
    let mut proof = false;
    let mut foreign = 0;
    for fact in &catalog.0 {
        if fact.table == step.table {
            if fact.kind == "column" && fact.name == op.column {
                let mut m: Value = serde_json::from_str(&fact.detail)?;
                let storage = if uuid {
                    m[0] == "varchar(36)" && m[4] == "utf8mb4_0900_bin"
                } else {
                    m[0] == "bigint" && m[4].is_null()
                };
                if !storage || m[1] != if op.nullable { "YES" } else { "NO" } || !m[3].is_null() {
                    return Err(invalid());
                }
                // Type and collation were validated above. Every other
                // property, including ordinal, must match the predecessor.
                m[0] = Value::Null;
                m[4] = Value::Null;
                owner = Some(m);
                continue;
            }
            if fact.kind == "column" && fact.name == op.proof {
                let m: Value = serde_json::from_str(&fact.detail)?;
                if m[0] != "bigint"
                    || m[1] != "YES"
                    || m[2] != op.position
                    || !m[3].is_null()
                    || !m[4].is_null()
                    || m[5] != ""
                    || (!m[6].is_null() && m[6] != "")
                    || !fact.stamp.is_empty()
                {
                    return Err(invalid());
                }
                proof = true;
                continue;
            }
            if fact.name == op.name && matches!(fact.kind, "constraint" | "member" | "foreign") {
                let m: Value = serde_json::from_str(&fact.detail)?;
                let (bit, valid) = match fact.kind {
                    "constraint" if m[0] == "FOREIGN KEY" => (1, m[1] == "YES" && m[2].is_null()),
                    "member" if !m[2].is_null() => (
                        2,
                        m[0] == 1
                            && m[1] == op.column
                            && m[3] == "id"
                            && m[4] == 1
                            && parent.is_some_and(|p| m[2] == p.as_str()),
                    ),
                    "foreign" => (
                        4,
                        (m[0] == "NO ACTION" || m[0] == "RESTRICT")
                            && m[1] == "RESTRICT"
                            && m[3] == "PRIMARY"
                            && parent.is_some_and(|p| m[2] == p.as_str()),
                    ),
                    // A same-named UNIQUE constraint stays in the guard.
                    _ => (0, true),
                };
                if !valid || bit & foreign != 0 {
                    return Err(invalid());
                }
                if bit != 0 {
                    foreign |= bit;
                    continue;
                }
            }
        }
        retained.push(step.retained(fact));
    }
    if proof != matches!(phase, 1 | 2) || foreign != if parent.is_some() { 7 } else { 0 } {
        return Err(invalid());
    }
    let guard = digest(&serde_json::to_vec(&(
        before,
        retained,
        next,
        owner.ok_or_else(invalid)?,
    ))?);
    Ok(step.guard_marker(&guard, next))
}
