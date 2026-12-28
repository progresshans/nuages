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
    const SELECT: &'static str = "SELECT id, slot, file_name, size, storage_key, digest, backend, status, publishing FROM nuages_attachment";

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
    pub(super) async fn reserve(
        &self,
        table: &str,
        owner: &str,
        records: Vec<Record>,
    ) -> Result<Batch> {
        let batch = Batch {
            id: hex::encode(random::<16>()?),
            records,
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

        Ok(batch)
    }

    /// Extend only a live, complete batch. Mark the one outgoing write in
    /// the same transaction so cleanup knows whether an object may arrive.
    pub(super) async fn renew(&self, batch: &Batch, dispatch: Option<&Record>) -> Result<()> {
        let mut tx = self.pool.begin_write().await?;
        let now = tx.dialect().now();
        let active =
            format!("batch_id = ? AND status IN ('writing','staged') AND expires_at > {now}");
        db::query(format!(
            "UPDATE nuages_attachment SET expires_at = {now} + ? + 1 WHERE {active}"
        ))
        .bind(self.ttl)
        .bind(&batch.id)
        .execute(&mut tx)
        .await?;
        // MySQL may report zero changed rows during a same-second renewal.
        let held: i64 = db::query_scalar(format!(
            "SELECT COUNT(*) FROM nuages_attachment WHERE {active}"
        ))
        .bind(&batch.id)
        .fetch_one(&mut tx)
        .await?;
        if held != batch.records.len() as i64 {
            return Err(Error::Unavailable);
        }
        if let Some(file) = dispatch {
            let started = db::query(
                "UPDATE nuages_attachment SET publishing = 1
                WHERE id = ? AND batch_id = ? AND status = 'writing' AND publishing = 0",
            )
            .bind(&file.id)
            .bind(&batch.id)
            .execute(&mut tx)
            .await?;
            if started.rows_affected() != 1 {
                return Err(Error::Unavailable);
            }
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }

    pub(super) async fn publish(
        &self,
        batch: &Batch,
        file: &Record,
        bytes: impl Into<super::transfer::Payload>,
        permit: &super::transfer::Permit,
    ) -> Result<()> {
        let interval = Duration::from_millis(self.ttl as u64 * 500);
        let mut heartbeat = tokio::time::Instant::now() + interval;
        self.renew(batch, Some(file)).await?;
        let result = {
            let write = self.store.create(file, bytes, permit);
            tokio::pin!(write);
            loop {
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(heartbeat) => {
                        self.renew(batch,None).await?;
                        heartbeat = tokio::time::Instant::now() + interval;
                    },
                    ready = &mut write => break ready,
                }
            }
        };
        if matches!(result, Err(Error::Duplicate)) {
            // A rejected create is conclusive. It grants no authority over
            // the pre-existing object, even if the bytes happen to match.
            db::query(
                "DELETE FROM nuages_attachment WHERE id = ? AND batch_id = ? AND publishing = 1",
            )
            .bind(&file.id)
            .bind(&batch.id)
            .execute(&self.pool)
            .await?;
            return Err(Error::Unavailable);
        }
        result?;
        let saved = db::query(format!(
            "UPDATE nuages_attachment SET status = 'staged', publishing = 0
             WHERE id = ? AND batch_id = ? AND status = 'writing' AND publishing = 1 AND expires_at > {}",
            self.pool.dialect().now()
        )).bind(&file.id).bind(&batch.id).execute(&self.pool).await?;
        if saved.rows_affected() != 1 {
            return Err(Error::Unavailable);
        }
        self.store.acknowledged(file).await
    }

    pub(crate) async fn stage(&self, table: &str, owner: &str, uploads: Uploads) -> Result<Batch> {
        let batch = self.reserve(table, owner, uploads.records).await?;
        for (file, bytes) in batch.records.iter().zip(uploads.data) {
            if let Err(error) = self.publish(&batch, file, bytes, &uploads.permit).await {
                self.abort(&batch, table, owner).await;
                return Err(error);
            }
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
        // Reservations never issued to storage need no object cleanup.
        // An interrupted publication is left for expiry reconciliation.
        let discard = async {
            db::query("DELETE FROM nuages_attachment WHERE batch_id = ? AND status = 'writing' AND publishing = 0")
                .bind(&batch.id).execute(&self.pool).await?;
            db::query("UPDATE nuages_attachment SET status = 'retired' WHERE batch_id = ? AND status = 'staged'")
                .bind(&batch.id).execute(&self.pool).await?;
            self.cleanup(Some((table, owner))).await
        };
        if let Err(error) = discard.await {
            tracing::warn!(code = error.code(), "unlinked attachment cleanup deferred");
        }
    }

    /// Request paths only examine the affected owner. The operator command
    /// also recovers expired uploads and abandoned deletion claims.
    pub(crate) async fn cleanup(&self, only: Option<(&str, &str)>) -> Result<usize> {
        self.pool
            .metrics()
            .cleanup()
            .start()
            .finish(self.collect_retired(only).await)
    }

    async fn collect_retired(&self, only: Option<(&str, &str)>) -> Result<usize> {
        let now = self.pool.dialect().now();
        let eligible = format!(
            "(status = 'retired' OR
             (status IN ('writing', 'staged', 'deleting') AND expires_at <= {now}))"
        );
        let mut query = db::query(format!("{} WHERE {eligible}", Record::SELECT));
        if let Some((table, owner)) = only {
            query
                .push(" AND publishing = 0 AND owner_table = ")
                .push_bind(table)
                .push(" AND owner_key = ")
                .push_bind(owner);
        }
        let mut count = 0;
        let mut failed = None;
        for row in query.fetch_all(&self.pool).await? {
            let publishing: bool = row.try_get("publishing")?;
            let status: String = row.try_get("status")?;
            let file = Record::decode(row, self.store.namespace())?;
            if !publishing && status == "writing" {
                count += db::query(format!(
                    "DELETE FROM nuages_attachment WHERE id = ?
                    AND status = 'writing' AND publishing = 0 AND expires_at <= {now}"
                ))
                .bind(&file.id)
                .execute(&self.pool)
                .await?
                .rows_affected() as usize;
                continue;
            }
            let claimed = db::query(format!(
                "UPDATE nuages_attachment SET status = 'deleting',
                    expires_at = {now} + ? + 1 WHERE id = ? AND status = ? AND publishing = ? AND {eligible}"
            ))
            .bind(self.ttl)
            .bind(&file.id)
            .bind(&status)
            .bind(publishing)
            .execute(&self.pool)
            .await?;
            if claimed.rows_affected() == 0 {
                continue;
            }
            match self.store.remove(&file, publishing).await {
                Ok(found) if found || !publishing => (),
                result => {
                    // Absence after a lost response is not proof that a PUT
                    // will never complete. Keep its key, owner marker and
                    // digest for future operator passes, but no original name.
                    db::query(
                        "UPDATE nuages_attachment SET status = 'retired', file_name = 'pending'
                        WHERE id = ? AND status = 'deleting'",
                    )
                    .bind(&file.id)
                    .execute(&self.pool)
                    .await?;
                    if let Err(error) = result {
                        failed.get_or_insert(error);
                    }
                    continue;
                }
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
