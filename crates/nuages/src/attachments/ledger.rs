//! Only a linked row is readable. A retired row can never be linked again.
//! The single-row state machine makes attachment and cleanup claims exclusive.
use std::{collections::BTreeSet, time::Duration};

use super::{Files, Uploads, upload::valid_filename};
use crate::{
    Error, Result,
    db::{self, Conn, Dialect, Row},
    objects::random,
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub id: String,
    pub slot: String,
    pub name: String,
    pub size: i64,
    pub(super) key: [u8; 32],
    pub(super) digest: [u8; 32],
}

impl Record {
    const SELECT: &'static str =
        "SELECT id, slot, file_name, size, storage_key, digest, backend FROM nuages_attachment";

    fn decode(row: Row, namespace: &str) -> Result<Self> {
        let file = Self {
            id: row.try_get(0)?,
            slot: row.try_get(1)?,
            name: row.try_get(2)?,
            size: row.try_get(3)?,
            key: row
                .try_get::<Vec<u8>>(4)?
                .try_into()
                .map_err(|_| Error::Storage)?,
            digest: row
                .try_get::<Vec<u8>>(5)?
                .try_into()
                .map_err(|_| Error::Storage)?,
        };
        if row.try_get::<String>(6)? != namespace || file.size <= 0 || !valid_filename(&file.name) {
            return Err(Error::Storage);
        }
        Ok(file)
    }
}

pub(crate) struct Batch {
    id: String,
    pub records: Vec<Record>,
}

impl Files {
    /// Bind on first activation, even before the first upload. Competing
    /// processes serialize on one row; the losing configuration never opens.
    pub(crate) async fn check_namespace(&self) -> Result<()> {
        let mut tx = self.pool.begin_write().await?;
        let conflict = match tx.dialect() {
            Dialect::MySql => "ON DUPLICATE KEY UPDATE id = id",
            _ => "ON CONFLICT(id) DO NOTHING",
        };
        db::query(format!(
            "INSERT INTO nuages_attachment_store (id, backend) VALUES (1, ?) {conflict}"
        ))
        .bind(self.store.namespace())
        .execute(&mut tx)
        .await?;
        let bound: String = db::query_scalar(format!(
            "SELECT backend FROM nuages_attachment_store WHERE id = 1{}",
            tx.dialect().for_update()
        ))
        .fetch_one(&mut tx)
        .await?;
        if bound != self.store.namespace() {
            tx.rollback().await?;
            return Err(Error::Schema(
                "attachment storage does not match this database. Restore the associated store and its identity".into(),
            ));
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }

    pub(crate) async fn linked(
        &self,
        conn: &mut Conn,
        table: &str,
        owner: &str,
    ) -> Result<Vec<Record>> {
        db::query(format!(
            "{} WHERE owner_table = ? AND owner_key = ? AND status = 'linked'
            ORDER BY position_in_slot, id",
            Record::SELECT
        ))
        .bind(table)
        .bind(owner)
        .fetch_all(conn)
        .await?
        .into_iter()
        .map(|row| Record::decode(row, self.store.namespace()))
        .collect()
    }

    /// Commit the whole inventory before the first write, including the
    /// digest needed to recognize either a finished or an interrupted write.
    pub(crate) async fn stage(&self, table: &str, owner: &str, uploads: Uploads) -> Result<Batch> {
        let batch = Batch {
            id: hex::encode(random::<16>()?),
            records: uploads.records,
        };
        let mut tx = self.pool.begin_write().await?;
        // The database clock is rounded down to seconds. Round the expiry
        // up so even a one-second lease spans a complete heartbeat.
        let now = self.pool.dialect().now();
        for (index, file) in batch.records.iter().enumerate() {
            db::query(format!(
                "INSERT INTO nuages_attachment (id, batch_id, owner_table, owner_key, slot,
                    position_in_slot, file_name, backend, storage_key, size, digest, status, expires_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'writing', {now} + ? + 1)"
            )).bind(&file.id).bind(&batch.id).bind(table).bind(owner).bind(&file.slot)
                .bind(index as i64).bind(&file.name).bind(self.store.namespace())
                .bind(file.key.as_slice()).bind(file.size).bind(file.digest.as_slice())
                .bind(self.ttl).execute(&mut tx).await?;
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;

        // Keep every member of the batch alive while publishing. A cancelled
        // request leaves only expiring inventory, never a visible partial set.
        let write = async {
            for (file, bytes) in batch.records.iter().zip(uploads.data) {
                if let Err(error) = self.store.create(file, bytes).await {
                    return Err((&file.id, error));
                }
            }
            Ok(())
        };
        let result = {
            tokio::pin!(write);
            let interval = Duration::from_millis(self.ttl as u64 * 500);
            loop {
                tokio::select! {
                    ready = &mut write => break ready,
                    _ = tokio::time::sleep(interval) => {
                        db::query(format!(
                            "UPDATE nuages_attachment SET expires_at = {now} + ? + 1
                             WHERE batch_id = ? AND status = 'writing'"
                        )).bind(self.ttl).bind(&batch.id).execute(&self.pool).await?;
                    }
                }
            }
        };
        if let Err((id, error)) = result {
            if matches!(error, Error::Duplicate) {
                // The rejected target already existed before our upload.
                db::query(
                    "DELETE FROM nuages_attachment WHERE id = ? AND batch_id = ?
                           AND status = 'writing'",
                )
                .bind(id)
                .bind(&batch.id)
                .execute(&self.pool)
                .await?;
            } else if self.store.is_remote() {
                // A timed-out PUT may still be in flight. Keep its inventory
                // through the grace period, even when GET returns 404 now.
                return Err(error);
            }
            self.abort(&batch, table, owner).await;
            return Err(Error::Unavailable);
        }
        // This UPDATE is outside the heartbeat loop. A single-connection
        // pool must never wait for a second checkout from the same request.
        let staged = db::query(format!(
            "UPDATE nuages_attachment SET status = 'staged', expires_at = {now} + ? + 1
             WHERE batch_id = ? AND status = 'writing'"
        ))
        .bind(self.ttl)
        .bind(&batch.id)
        .execute(&self.pool)
        .await?;
        if staged.rows_affected() != batch.records.len() as u64 {
            self.abort(&batch, table, owner).await;
            return Err(Error::Unavailable);
        }
        Ok(batch)
    }

    /// Run under the owner lock, with the same connection as revision and
    /// audit. A failed claim rolls back every retirement in this command.
    pub(crate) async fn replace(
        &self,
        conn: &mut Conn,
        table: &str,
        owner: &str,
        batch: &Batch,
    ) -> Result<()> {
        let slots: BTreeSet<_> = batch.records.iter().map(|f| &f.slot).collect();
        for slot in slots {
            db::query(
                "UPDATE nuages_attachment SET status = 'retired'
                WHERE owner_table = ? AND owner_key = ? AND slot = ? AND status = 'linked'",
            )
            .bind(table)
            .bind(owner)
            .bind(slot)
            .execute(&mut *conn)
            .await?;
        }
        let linked = db::query(format!(
            "UPDATE nuages_attachment SET status = 'linked', expires_at = 0
             WHERE owner_table = ? AND owner_key = ? AND batch_id = ? AND status = 'staged'
             AND expires_at > {}",
            conn.dialect().now()
        ))
        .bind(table)
        .bind(owner)
        .bind(&batch.id)
        .execute(conn)
        .await?;
        if linked.rows_affected() != batch.records.len() as u64 {
            return Err(Error::StaleVersion);
        }
        Ok(())
    }

    pub(crate) async fn retire(
        &self,
        conn: &mut Conn,
        table: &str,
        owner: &str,
        id: Option<&str>,
    ) -> Result<()> {
        let mut query = db::query(
            "UPDATE nuages_attachment SET status = 'retired'
            WHERE owner_table = ? AND owner_key = ? AND status = 'linked'",
        )
        .bind(table)
        .bind(owner);
        if let Some(id) = id {
            query.push(" AND id = ").push_bind(id);
        }
        let retired = query.execute(conn).await?;
        if id.is_some() && retired.rows_affected() != 1 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    pub(crate) async fn abort(&self, batch: &Batch, table: &str, owner: &str) {
        if db::query(
            "UPDATE nuages_attachment SET status = 'retired'
                      WHERE batch_id = ? AND status IN ('writing','staged')",
        )
        .bind(&batch.id)
        .execute(&self.pool)
        .await
        .is_err()
            || self.cleanup(Some((table, owner))).await.is_err()
        {
            tracing::warn!("unlinked attachment cleanup deferred");
        }
    }

    /// Request paths only examine the affected owner. The operator command
    /// also recovers expired uploads and abandoned deletion claims.
    pub(crate) async fn cleanup(&self, only: Option<(&str, &str)>) -> Result<usize> {
        let now = self.pool.dialect().now();
        let eligible = format!(
            "(status = 'retired' OR
             (status IN ('writing', 'staged', 'deleting') AND expires_at <= {now}))"
        );
        let mut query = db::query(format!("{} WHERE {eligible}", Record::SELECT));
        if let Some((table, owner)) = only {
            query
                .push(" AND owner_table = ")
                .push_bind(table)
                .push(" AND owner_key = ")
                .push_bind(owner);
        }
        let mut count = 0;
        let mut failed = None;
        for row in query.fetch_all(&self.pool).await? {
            let file = Record::decode(row, self.store.namespace())?;
            let claimed = db::query(format!(
                "UPDATE nuages_attachment SET status = 'deleting',
                    expires_at = {now} + ? + 1 WHERE id = ? AND {eligible}"
            ))
            .bind(self.ttl)
            .bind(&file.id)
            .execute(&self.pool)
            .await?;
            if claimed.rows_affected() == 0 {
                continue;
            }
            if let Err(error) = self.store.remove(&file).await {
                db::query(
                    "UPDATE nuages_attachment SET status = 'retired'
                    WHERE id = ? AND status = 'deleting'",
                )
                .bind(file.id)
                .execute(&self.pool)
                .await?;
                failed.get_or_insert(error);
                continue;
            }
            count += db::query("DELETE FROM nuages_attachment WHERE id = ? AND status = 'deleting'")
                .bind(file.id)
                .execute(&self.pool)
                .await?
                .rows_affected() as usize;
        }
        failed.map_or(Ok(count), Err)
    }
}
