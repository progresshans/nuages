use object_store::ObjectStoreExt;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Write},
    time::Duration,
};

use super::{Error, Media, Result, Staged, transform::Variant};
pub(super) use crate::objects::{open, pending, start_write};
use crate::{
    db,
    objects::{location, random, recover_write},
};

impl Media {
    pub(super) async fn reserve(&self, variants: &[Variant; 2]) -> Result<(Staged, [[u8; 32]; 2])> {
        let stage = Staged {
            id: hex::encode(random::<16>()?),
        };
        let keys = [random::<32>()?, random::<32>()?];

        // Commit the exact recovery inventory before the first object write.
        // A dropped request can leave an unlinked stage, never an attachment.
        let mut tx = self.pool.begin_write().await?;
        db::query(format!(
            "INSERT INTO nuages_media (id, status, expires_at)
             VALUES (?, 'writing', {now} + ?)",
            now = self.pool.dialect().now()
        ))
        .bind(&stage.id)
        .bind(i64::from(self.options.staging_ttl_secs))
        .execute(&mut *tx)
        .await?;
        for (variant, key) in variants.iter().zip(keys.iter()) {
            db::query(
                "INSERT INTO nuages_variant (file_id, role, storage_key, mime, width, height, size, digest)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&stage.id).bind(variant.role).bind(key.as_slice()).bind(variant.mime)
            .bind(i64::from(variant.width)).bind(i64::from(variant.height))
            .bind(variant.bytes.len() as i64).bind(variant.hash.as_slice())
            .execute(&mut *tx).await?;
        }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok((stage, keys))
    }

    pub(super) async fn persist(&self, variants: [Variant; 2]) -> Result<Staged> {
        let (stage, keys) = self.reserve(&variants).await?;
        for (variant, key) in variants.into_iter().zip(keys) {
            if let Err(err) = self.write(&stage, &key, variant.bytes).await {
                // Retire this upload only. A subsequent cleanup will tolerate
                // either a missing object or one durable write out of two.
                self.abort(&stage).await?;
                return Err(err);
            }
        }
        let ready = db::query(format!(
            "UPDATE nuages_media SET status = 'staged', expires_at = {now} + ?
             WHERE id = ? AND status = 'writing'",
            now = self.pool.dialect().now()
        ))
        .bind(i64::from(self.options.staging_ttl_secs))
        .bind(&stage.id)
        .execute(&self.pool)
        .await?;
        if ready.rows_affected() != 1 {
            return Err(Error::Unavailable);
        }
        Ok(stage)
    }

    async fn write(&self, stage: &Staged, key: &[u8; 32], bytes: Vec<u8>) -> Result<()> {
        let path = location(key)?;
        let scratch = pending(key);
        let local = self
            .store
            .path_to_filesystem(&scratch)
            .map_err(|_| Error::Unavailable)?;
        let owned_key = *key;
        let write = async {
            let file = tokio::task::spawn_blocking(move || -> io::Result<File> {
                let size = bytes.len() as u64;
                let mut file = start_write(&local, &owned_key, size)?;
                file.write_all(&bytes)?;
                file.set_len(size)?;
                file.sync_all()?;
                Ok(file)
            })
            .await
            .map_err(|_| Error::Internal)?
            .map_err(|_| Error::Unavailable)?;
            let result = self.store.rename_if_not_exists(&scratch, &path).await;
            if matches!(result, Err(object_store::Error::AlreadyExists { .. })) {
                // The final object belongs to someone else. Forget only our
                // reservation and remove our locked, completed write.
                db::query("DELETE FROM nuages_variant WHERE file_id = ? AND storage_key = ?")
                    .bind(&stage.id)
                    .bind(key.as_slice())
                    .execute(&self.pool)
                    .await?;
                self.store
                    .delete(&scratch)
                    .await
                    .map_err(|_| Error::Unavailable)?;
            }
            drop(file);
            result.map_err(|_| Error::Unavailable)
        };
        tokio::pin!(write);
        let ttl = i64::from(self.options.staging_ttl_secs);
        let heartbeat = Duration::from_millis(u64::from(self.options.staging_ttl_secs) * 500);
        loop {
            tokio::select! {
                result = &mut write => return result,
                _ = tokio::time::sleep(heartbeat) => {
                    let renewed = db::query(format!("UPDATE nuages_media SET expires_at = {now} + ?
                         WHERE id = ? AND status = 'writing'", now=self.pool.dialect().now()))
                    .bind(ttl).bind(&stage.id).execute(&self.pool).await?;
                    if renewed.rows_affected() != 1 {
                        return Err(Error::Unavailable);
                    }
                }
            }
        }
    }

    pub(crate) async fn abort(&self, stage: &Staged) -> Result<()> {
        db::query(
            "UPDATE nuages_media SET status = 'retired'
             WHERE id = ? AND status IN ('writing', 'staged')
             AND NOT EXISTS (SELECT 1 FROM nuages_cover WHERE file_id = nuages_media.id)",
        )
        .bind(&stage.id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Caller checks article visibility and the current field link. Check the
    /// link again here, including after object I/O that could race replacement.
    pub(crate) async fn read(&self, id: &str, variant: &str) -> Result<(Vec<u8>, &'static str)> {
        let (key, mime, size, digest) = db::query_as::<(Vec<u8>, String, i64, Vec<u8>)>(
            "SELECT v.storage_key, v.mime, v.size, v.digest FROM nuages_variant v
             JOIN nuages_cover c ON c.file_id = v.file_id
             WHERE v.file_id = ? AND v.role = ?",
        )
        .bind(id)
        .bind(variant)
        .fetch_one(&self.pool)
        .await?;
        let mime = match mime.as_str() {
            "image/jpeg" => "image/jpeg",
            "image/png" => "image/png",
            _ => return Err(Error::Storage),
        };
        let bytes = self.contents(&key, size, &digest).await?;
        let linked: bool =
            db::query_scalar("SELECT EXISTS (SELECT 1 FROM nuages_cover WHERE file_id = ?)")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
        if !linked {
            return Err(Error::NotFound);
        }
        Ok((bytes.ok_or(Error::Unavailable)?, mime))
    }

    /// A missing object is fine during idempotent cleanup. If a file in the
    /// private directory was replaced outside Nuages, never serve or delete it.
    async fn contents(&self, key: &[u8], size: i64, digest: &[u8]) -> Result<Option<Vec<u8>>> {
        let path = location(key)?;
        let local = self
            .store
            .path_to_filesystem(&path)
            .map_err(|_| Error::Unavailable)?;
        match tokio::fs::symlink_metadata(local).await {
            Ok(meta) if meta.is_file() => (),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(Error::Unavailable),
        }
        let result = match self.store.get(&path).await {
            Ok(result) => result,
            Err(object_store::Error::NotFound { .. }) => return Ok(None),
            Err(_) => return Err(Error::Unavailable),
        };
        if size <= 0 || result.meta.size != size as u64 {
            return Err(Error::Unavailable);
        }
        let bytes = result.bytes().await.map_err(|_| Error::Unavailable)?;
        let hash = digest.to_owned();
        tokio::task::spawn_blocking(move || {
            if bytes.len() as i64 != size || Sha256::digest(&bytes)[..] != hash {
                return Err(Error::Unavailable);
            }
            Ok(Some(bytes.to_vec()))
        })
        .await
        .map_err(|_| Error::Internal)?
    }

    /// Never enumerate the storage directory. Only DB-tracked unlinked files
    /// can enter deletion. An expired deletion claim can be resumed after a
    /// process crash. The link FK is an additional guard against row deletion.
    pub(crate) async fn cleanup(&self) -> Result<usize> {
        self.pool
            .metrics()
            .cleanup()
            .start()
            .finish(self.collect_retired().await)
    }

    async fn collect_retired(&self) -> Result<usize> {
        let ids: Vec<String> = db::query_scalar(format!(
            "SELECT id FROM nuages_media WHERE status = 'retired'
             OR (status IN ('writing', 'staged', 'deleting') AND expires_at <= {now})",
            now = self.pool.dialect().now()
        ))
        .fetch_all(&self.pool)
        .await?;
        let mut count = 0;
        let mut error = None;
        for id in ids {
            let claimed = db::query(format!(
                "UPDATE nuages_media SET status = 'deleting', expires_at = {now} + ?
                 WHERE id = ? AND (status = 'retired'
                 OR (status IN ('writing', 'staged', 'deleting') AND expires_at <= {now}))
                 AND NOT EXISTS (SELECT 1 FROM nuages_cover WHERE file_id = nuages_media.id)",
                now = self.pool.dialect().now()
            ))
            .bind(i64::from(self.options.staging_ttl_secs))
            .bind(&id)
            .execute(&self.pool)
            .await?;
            if claimed.rows_affected() == 0 {
                continue;
            }
            match self.delete_claim(&id).await {
                Ok(removed) => count += removed,
                Err(err) => {
                    db::query("UPDATE nuages_media SET status = 'retired' WHERE id = ? AND status = 'deleting'")
                        .bind(&id).execute(&self.pool).await?;
                    error.get_or_insert(err);
                }
            }
        }
        error.map_or(Ok(count), Err)
    }

    async fn delete_claim(&self, id: &str) -> Result<usize> {
        let rows = db::query_as::<(Vec<u8>, i64, Vec<u8>)>(
            "SELECT storage_key, size, digest FROM nuages_variant WHERE file_id = ?",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        for (key, size, digest) in rows {
            if key.len() != 32 || size <= 0 {
                return Err(Error::Storage);
            }
            let scratch = self
                .store
                .path_to_filesystem(&pending(&key))
                .map_err(|_| Error::Unavailable)?;
            let (key, digest) = tokio::task::spawn_blocking(move || {
                recover_write(&scratch, &key, size as u64, &digest)?;
                Ok::<_, Error>((key, digest))
            })
            .await
            .map_err(|_| Error::Internal)??;
            if self.contents(&key, size, &digest).await?.is_some() {
                match self.store.delete(&location(&key)?).await {
                    Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
                    Err(_) => return Err(Error::Unavailable),
                }
            }
        }
        let removed = db::query(
            "DELETE FROM nuages_media WHERE id = ? AND status = 'deleting'
             AND NOT EXISTS (SELECT 1 FROM nuages_cover WHERE file_id = nuages_media.id)",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(removed.rows_affected() as usize)
    }
}
