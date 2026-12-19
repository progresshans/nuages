use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    time::Duration,
};

use object_store::{ObjectStoreExt, local::LocalFileSystem, path::Path as ObjectPath};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};

use super::{Error, Media, Result, Staged, transform::Variant};
use crate::db;

pub(super) fn open(root: &Path) -> Result<LocalFileSystem> {
    // LocalFileSystem can follow symlinks. Keep its namespace private and
    // flat, and never turn a client filename or public ID into a storage key.
    let objects = root.join("objects");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for dir in [root, objects.as_path()] {
        builder.create(dir).map_err(|_| Error::Unavailable)?;
        let metadata = std::fs::symlink_metadata(dir).map_err(|_| Error::Unavailable)?;
        if !metadata.is_dir() {
            return Err(Error::Schema(
                "image storage requires a real directory".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mask = if dir == root { 0o022 } else { 0o077 };
            if metadata.permissions().mode() & mask != 0 {
                return Err(Error::Schema(
                    "image storage requires a private directory".into(),
                ));
            }
        }
    }
    Ok(LocalFileSystem::new_with_prefix(objects)
        .map_err(|_| Error::Unavailable)?
        .with_fsync(true))
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut key = [0; N];
    OsRng
        .try_fill_bytes(&mut key)
        .map_err(|_| Error::Internal)?;
    Ok(key)
}

fn location(key: &[u8]) -> Result<ObjectPath> {
    if key.len() != 32 {
        return Err(Error::Storage);
    }
    Ok(ObjectPath::from(hex::encode(key)))
}

// LocalFileSystem::put may leave its own untracked temporary filename on
// process death. Reserve the exact temporary path from the DB inventory,
// then use object_store for conditional publication, reads and removal.
pub(super) fn pending(key: &[u8]) -> ObjectPath {
    ObjectPath::from(format!(".nuages-{}.part", hex::encode(Sha256::digest(key))))
}

pub(super) fn start_write(path: &Path, key: &[u8], size: u64) -> io::Result<File> {
    let mut file = File::create_new(path)?;
    file.try_lock().map_err(io::Error::other)?;
    // An interrupted write cannot match the final digest yet. Keep the
    // private key as an ownership marker beyond the end until all bytes
    // have been written. Truncate it before publishing the image.
    file.seek(SeekFrom::Start(size))?;
    file.write_all(key)?;
    file.rewind()?;
    Ok(file)
}

fn recover_write(path: &Path, key: &[u8], size: u64, digest: &[u8]) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(meta) if meta.is_file() => (),
        _ => return Err(Error::Unavailable),
    }
    let mut file = File::options()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| Error::Unavailable)?;
    file.try_lock().map_err(|_| Error::Unavailable)?;
    let len = file.metadata()?.len();
    let owned = if len == size + 32 {
        let mut marker = [0; 32];
        file.seek(SeekFrom::Start(size))?;
        file.read_exact(&mut marker)?;
        marker.as_slice() == key
    } else if len == size {
        // The process may have stopped after truncation, including between
        // the local store's hard link and removal of the temporary name.
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        &hash.finalize()[..] == digest
    } else {
        false
    };
    if !owned {
        return Err(Error::Unavailable);
    }
    fs::remove_file(path).map_err(|_| Error::Unavailable)
}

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
