//! A key change can remove its own completion marker. While it runs, store
//! the verified invariant fingerprint for the one in-flight table instead of
//! the complete catalog hash. Finalization restores ordinary history checks.
use super::super::{Batch, Catalog, Plan, Result, State, Step, Target, mismatch};
use super::{
    Fact, catalog, constraint, execute_step, minimum_spelling, stable_minimum, verify_references,
};
use crate::Error;
use sqlx::{AssertSqlSafe, Connection, MySqlConnection};

pub(super) async fn preflight(
    conn: &mut MySqlConnection,
    batch: &Batch,
    reverse: bool,
) -> Result<()> {
    for check in batch.checks(reverse) {
        let conflict = sqlx::query(AssertSqlSafe(check.sql.as_str()))
            .fetch_optional(&mut *conn)
            .await?;
        check.verify(conflict.map(crate::db::Row::MySql))?;
    }
    Ok(())
}

fn checkpoint(step: &Step, current: &Catalog, completed: bool) -> Result<String> {
    let Target::Keys(keys) = &step.target else {
        return Err(Error::Internal);
    };
    let (bound, changed) = keys.checkpoint(&step.table, current)?;
    if completed != changed {
        return Err(Error::Schema(format!(
            "unexpected constraint or index state on {}",
            step.table
        )));
    }
    Ok(bound)
}

// A later reversible ALTER can reprint a minimum on a different table.
// Compare a complete catalog with just those exact expressions normalized.
// File hashes, generated SQL and the active catalog remain byte-specific.
fn reprinted_hash(
    current: &Catalog,
    rewrite: impl Fn(&Fact) -> Option<Fact>,
) -> Result<Option<String>> {
    use std::borrow::Cow;
    let mut changed = false;
    let facts: Vec<_> = current
        .0
        .iter()
        .map(|fact| {
            if let Some(next) = rewrite(fact) {
                changed = true;
                Cow::Owned(next)
            } else {
                Cow::Borrowed(fact)
            }
        })
        .collect();
    if !changed {
        return Ok(None);
    }
    Ok(Some(super::super::digest(&serde_json::to_vec(&facts)?)))
}

// Older journals normalized the table being altered only. Reconstruct the
// historic mixed spelling from the last DDL for each table at this boundary.
// A freshly installed check had parentheses until a later ALTER reparsed it.
// There is exactly one such projection, never a search over permutations.
fn legacy_hash(plan: &Plan, id: i64, current: &Catalog) -> Result<Option<String>> {
    // Only a later reversible operation on the same table could have
    // printed its freshly installed minimum differently on this path.
    let (prefix, later) = plan
        .batches
        .split_at(plan.batches.partition_point(|b| b.id <= id));
    let touched = later
        .iter()
        .take_while(|b| !b.inverse.is_empty())
        .flat_map(|b| &b.steps)
        .map(|step| step.table.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    if touched.is_empty() {
        return Ok(None);
    }
    let mut last = std::collections::BTreeMap::new();
    for step in prefix.iter().flat_map(|b| &b.steps) {
        if touched.contains(step.table.as_str()) {
            last.insert(step.table.as_str(), &step.target);
        }
    }
    reprinted_hash(current, |fact| {
        if fact.kind != "constraint" {
            return None;
        }
        let fresh = match last.get(fact.table.as_str())? {
            Target::Table(_) => true,
            Target::Column(name) => constraint(&fact.table, name) == fact.name,
            Target::Transform { column, .. } => constraint(&fact.table, &column.name) == fact.name,
            _ => false,
        };
        minimum_spelling(fact, fresh)
    })
}

pub(in crate::data::migration::server) async fn begin(
    conn: &mut MySqlConnection,
    batch: &Batch,
    reverse: bool,
    current: &Catalog,
) -> Result<()> {
    let proof = checkpoint(&batch.steps(reverse)[0], current, false)?;
    let mut tx = conn.begin().await?;
    let result = if reverse {
        sqlx::query(
            "UPDATE nuages_migrations SET status='reverting',completed_steps=0,
                catalog_checksum=?,applied_at=NULL
            WHERE id=? AND status='applied' AND checksum=? AND catalog_checksum=?",
        )
        .bind(proof)
        .bind(batch.id)
        .bind(&batch.checksum)
        .bind(current.hash()?)
        .execute(&mut *tx)
        .await?
    } else {
        // Only a physical rollback needs a normalized predecessor digest.
        // A named inverse is an immutable event and preserves prior receipts.
        if batch
            .app
            .as_ref()
            .is_none_or(|event| event.undo_of.is_none())
            && let Some(expected) = reprinted_hash(current, stable_minimum)?
        {
            let previous = sqlx::query(
                "UPDATE nuages_migrations SET catalog_checksum=?
                WHERE id=? AND status='applied' AND catalog_checksum=?",
            )
            .bind(expected)
            .bind(batch.id - 1)
            .bind(current.hash()?)
            .execute(&mut *tx)
            .await?;
            if previous.rows_affected() != 1 {
                return Err(mismatch(
                    batch.id,
                    "catalog changed before reversible operation",
                ));
            }
        }
        sqlx::query(
            "INSERT INTO nuages_migrations
                (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum)
             VALUES (?,?,?,'applying',0,?)",
        )
        .bind(batch.id)
        .bind(&batch.checksum)
        .bind(&batch.ddl_checksum)
        .bind(proof)
        .execute(&mut *tx)
        .await?
    };
    if result.rows_affected() != 1 {
        return Err(mismatch(
            batch.id,
            "journal changed before reversible operation",
        ));
    }
    tx.commit().await.map_err(|_| Error::CommitUnknown)
}

// Once the predecessor is active again it must describe the exact live
// catalog. Publish that hash and remove the reverting marker atomically.
async fn finish_revert(
    conn: &mut MySqlConnection,
    plan: &Plan,
    batch: &Batch,
    completed: usize,
    current: &Catalog,
) -> Result<()> {
    let actual = current.hash()?;
    let mut tx = conn.begin().await?;
    let previous: String = sqlx::query_scalar(
        "SELECT catalog_checksum FROM nuages_migrations WHERE id=? AND status='applied' FOR UPDATE",
    )
    .bind(batch.id - 1)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| mismatch(batch.id, "missing predecessor during revert"))?;
    if previous != actual {
        if reprinted_hash(current, stable_minimum)?.as_ref() != Some(&previous)
            && legacy_hash(plan, batch.id, current)?.as_ref() != Some(&previous)
        {
            return Err(mismatch(
                batch.id,
                "reverted catalog does not match its predecessor",
            ));
        }
        let restored = sqlx::query(
            "UPDATE nuages_migrations SET catalog_checksum=?
             WHERE id=? AND status='applied' AND catalog_checksum=?",
        )
        .bind(actual)
        .bind(batch.id - 1)
        .bind(previous)
        .execute(&mut *tx)
        .await?;
        if restored.rows_affected() != 1 {
            return Err(mismatch(batch.id, "predecessor changed during revert"));
        }
    }
    let removed = sqlx::query(
        "DELETE FROM nuages_migrations
         WHERE id=? AND status='reverting' AND completed_steps=? AND checksum=? AND ddl_checksum=?",
    )
    .bind(batch.id)
    .bind(completed as i64)
    .bind(&batch.checksum)
    .bind(&batch.ddl_checksum)
    .execute(&mut *tx)
    .await?;
    if removed.rows_affected() != 1 {
        return Err(mismatch(batch.id, "journal changed during revert"));
    }
    tx.commit().await.map_err(|_| Error::CommitUnknown)
}

pub(super) async fn run(
    conn: &mut MySqlConnection,
    plan: &Plan,
    batch: &Batch,
    reverse: bool,
    current: &mut Catalog,
    resume: Option<&State>,
) -> Result<()> {
    preflight(conn, batch, reverse).await?;
    if resume.is_none() {
        begin(conn, batch, reverse, current).await?;
    }
    let stages = batch.steps(reverse);
    let status = if reverse { "reverting" } else { "applying" };
    for (i, step) in stages
        .iter()
        .enumerate()
        .skip(resume.map_or(0, |s| s.recorded))
    {
        if resume.is_none_or(|s| i >= s.observed) {
            let before = checkpoint(step, current, false)?;
            if let Err(error) = execute_step(conn, step, current, &before, batch.id, i).await {
                // A writer could have inserted a duplicate after our probe.
                if matches!(error, Error::Schema(_)) {
                    preflight(conn, batch, reverse).await?;
                }
                return Err(error);
            }
            *current = catalog(conn, plan).await?;
            if checkpoint(step, current, true)? != before {
                return Err(mismatch(
                    batch.id,
                    "constraint or index change modified unrelated objects",
                ));
            }
            verify_references(conn, plan, current).await?;
        }
        let result = if let Some(next) = stages.get(i + 1) {
            sqlx::query(
                "UPDATE nuages_migrations SET completed_steps=?,catalog_checksum=?
                WHERE id=? AND status=? AND completed_steps=?",
            )
            .bind(i as i64 + 1)
            .bind(checkpoint(next, current, false)?)
            .bind(batch.id)
            .bind(status)
            .bind(i as i64)
            .execute(&mut *conn)
            .await?
        } else if reverse {
            return finish_revert(conn, plan, batch, i, current).await;
        } else {
            return super::advance(conn, batch.id, i + 1, true, current).await;
        };
        if result.rows_affected() != 1 {
            return Err(mismatch(
                batch.id,
                "journal changed during reversible operation",
            ));
        }
    }
    Ok(())
}
