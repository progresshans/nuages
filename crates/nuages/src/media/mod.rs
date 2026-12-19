//! Optional local article covers. All attachment changes run on the caller's
//! authorized write transaction. Conversion and object I/O run outside it.

mod storage;
mod transform;

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use object_store::local::LocalFileSystem;
use sqlx::{Connection, SqliteConnection, SqlitePool};
use tempfile::NamedTempFile;
use tokio::sync::Semaphore;

use crate::error::{Error, Result};

pub(crate) const SCHEMA: &str = include_str!("schema.sql");

/// Resource limits for a single uploaded static JPEG or PNG. The display and
/// thumbnail sizes are bounding boxes, never minimums. Output limits are per
/// representation. Decoder allocation limits are best effort, separate from
/// the checked byte count for the decoded pixels.
#[derive(Clone, Debug)]
pub struct ImageOptions {
    pub max_upload_bytes: usize,
    pub max_width: u32,
    pub max_height: u32,
    pub max_pixels: u64,
    pub max_decoded_bytes: u64,
    pub display_edge: u32,
    pub thumb_edge: u32,
    pub max_output_bytes: usize,
    pub jpeg_quality: u8,
    pub max_concurrent: u16,
    pub max_queued: u16,
    /// An unlinked stage becomes eligible for reconciliation after this time.
    pub staging_ttl_secs: u32,
}

impl Default for ImageOptions {
    fn default() -> Self {
        // A 16 MP phone photo can occupy 128 MB as RGBA16. Limit concurrent
        // decoded buffers separately from the much smaller compressed input.
        Self {
            max_upload_bytes: 8 * 1024 * 1024,
            max_width: 8192,
            max_height: 8192,
            max_pixels: 16_000_000,
            max_decoded_bytes: 128 * 1024 * 1024,
            display_edge: 1600,
            thumb_edge: 320,
            max_output_bytes: 12 * 1024 * 1024,
            jpeg_quality: 85,
            max_concurrent: 2,
            max_queued: 4,
            staging_ttl_secs: 3600,
        }
    }
}

impl ImageOptions {
    pub(crate) fn validate(&self) -> Result<()> {
        if self.max_upload_bytes == 0
            || self.max_upload_bytes > isize::MAX as usize
            || self.max_width == 0
            || self.max_height == 0
            || self.max_pixels == 0
            || self.max_decoded_bytes == 0
            || self.max_decoded_bytes > isize::MAX as u64
            || self.thumb_edge == 0
            || self.thumb_edge > self.display_edge
            || self.max_output_bytes == 0
            || self.max_output_bytes > isize::MAX as usize
            || !(1..=100).contains(&self.jpeg_quality)
            || self.max_concurrent == 0
            || self.staging_ttl_secs == 0
        {
            return Err(Error::Schema("invalid image processing limits".into()));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Media {
    pool: SqlitePool,
    store: LocalFileSystem,
    options: ImageOptions,
    capacity: Arc<Semaphore>,
    workers: Arc<Semaphore>,
}

pub(crate) struct Staged {
    pub id: String,
}

impl Media {
    pub(crate) fn new(pool: SqlitePool, root: PathBuf, opts: ImageOptions) -> Result<Self> {
        opts.validate()?;
        let workers = usize::from(opts.max_concurrent);
        Ok(Self {
            pool,
            store: storage::open(&root)?,
            capacity: Arc::new(Semaphore::new(workers + usize::from(opts.max_queued))),
            workers: Arc::new(Semaphore::new(workers)),
            options: opts,
        })
    }

    pub(crate) async fn stage(&self, file: NamedTempFile) -> Result<Staged> {
        let slot = self
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Unavailable)?;
        let worker = self
            .workers
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Unavailable)?;
        let options = self.options.clone();
        // Cancellation cannot release CPU permits or remove the temporary
        // file out from under an already running blocking operation.
        let (variants, _slot, _worker) = tokio::task::spawn_blocking(move || {
            transform::transform(file, &options).map(|data| (data, slot, worker))
        })
        .await
        .map_err(|_| Error::Internal)??;
        self.persist(variants).await
    }

    /// The caller must have rechecked actor, object scope and expected
    /// revision in this transaction. Roll back the whole command on failure.
    pub(crate) async fn attach(
        &self,
        conn: &mut SqliteConnection,
        owner_table: &str,
        object: i64,
        stage: &Staged,
    ) -> Result<()> {
        require_transaction(conn)?;
        let claimed = sqlx::query(
            "UPDATE nuages_media SET status = 'linked', expires_at = 0
             WHERE id = ? AND status = 'staged' AND expires_at > unixepoch()",
        )
        .bind(&stage.id)
        .execute(&mut *conn)
        .await?;
        if claimed.rows_affected() != 1 {
            return Err(Error::StaleVersion);
        }
        self.detach(conn, owner_table, object).await?;
        sqlx::query("INSERT INTO nuages_cover (owner_table, object_id, file_id) VALUES (?, ?, ?)")
            .bind(owner_table)
            .bind(object)
            .bind(&stage.id)
            .execute(conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn detach(
        &self,
        conn: &mut SqliteConnection,
        owner_table: &str,
        object: i64,
    ) -> Result<bool> {
        require_transaction(conn)?;
        let id: Option<String> = sqlx::query_scalar(
            "DELETE FROM nuages_cover WHERE owner_table = ? AND object_id = ? RETURNING file_id",
        )
        .bind(owner_table)
        .bind(object)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(id) = id else { return Ok(false) };
        let retired = sqlx::query(
            "UPDATE nuages_media SET status = 'retired' WHERE id = ? AND status = 'linked'",
        )
        .bind(id)
        .execute(conn)
        .await?;
        if retired.rows_affected() != 1 {
            return Err(Error::Storage);
        }
        Ok(true)
    }

    pub(crate) async fn current(
        &self,
        conn: &mut SqliteConnection,
        owner_table: &str,
        object: i64,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT file_id FROM nuages_cover WHERE owner_table = ? AND object_id = ?",
        )
        .bind(owner_table)
        .bind(object)
        .fetch_optional(conn)
        .await?)
    }

    /// Request only the IDs that have already passed the resource scope.
    pub(crate) async fn current_many(
        &self,
        conn: &mut SqliteConnection,
        owner_table: &str,
        objects: &[i64],
    ) -> Result<HashMap<i64, String>> {
        if objects.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = sqlx::query_as::<_, (i64, String)>(
            "SELECT object_id, file_id FROM nuages_cover WHERE owner_table = ?
             AND object_id IN (SELECT value FROM json_each(?))",
        )
        .bind(owner_table)
        .bind(serde_json::to_string(objects)?)
        .fetch_all(conn)
        .await?;
        Ok(rows.into_iter().collect())
    }
}

fn require_transaction(conn: &SqliteConnection) -> Result<()> {
    if !conn.is_in_transaction() {
        return Err(Error::Invalid(
            "attachment changes require a write transaction",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
