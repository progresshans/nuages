//! A key change can remove its own completion marker. While it runs, store
//! the verified invariant fingerprint for the one in-flight table instead of
//! the complete catalog hash. Finalization restores ordinary history checks.
use super::super::{Batch, Catalog, Plan, Result, State, Step, Target, mismatch};
use super::{catalog, execute_step, verify_references};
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

// ALTER reparses negative literals in existing CHECKs. Prepare the exact
// catalog expected after undoing this batch, leaving other tables untouched.
// Store that physical checkpoint atomically with the in-flight operation.
// File and SQL checksums are immutable.
fn restored_catalog(batch: &Batch, current: &Catalog) -> Result<Option<String>> {
    use std::borrow::Cow;
    let mut changed = false;
    let facts: Vec<_> = current
        .0
        .iter()
        .map(|f| {
            if let Some(next) = super::stable_minimum(f)
                && batch.steps.iter().any(|s| s.table == f.table)
            {
                changed = true;
                Cow::Owned(next)
            } else {
                Cow::Borrowed(f)
            }
        })
        .collect();
    if !changed {
        return Ok(None);
    }
    Ok(Some(super::super::digest(&serde_json::to_vec(&facts)?)))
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
        if let Some(expected) = restored_catalog(batch, current)? {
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
                return Err(mismatch(batch.id, "catalog changed before index operation"));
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
            let previous: String = sqlx::query_scalar(
                "SELECT catalog_checksum FROM nuages_migrations WHERE id=? AND status='applied'",
            )
            .bind(batch.id - 1)
            .fetch_one(&mut *conn)
            .await?;
            if previous != current.hash()? {
                return Err(mismatch(
                    batch.id,
                    "reverted catalog does not match its predecessor",
                ));
            }
            sqlx::query(
                "DELETE FROM nuages_migrations
                 WHERE id=? AND status='reverting' AND completed_steps=?",
            )
            .bind(batch.id)
            .bind(i as i64)
            .execute(&mut *conn)
            .await?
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
