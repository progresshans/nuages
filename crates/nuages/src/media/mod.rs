//! Optional local article covers. All attachment changes run on the caller's
//! authorized write transaction. Conversion and object I/O run outside it.

mod storage;
mod transform;

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use crate::{
    data::{Key, ObjectId},
    db::{self, Conn, Pool},
    effects::target,
};
use object_store::local::LocalFileSystem;
use tempfile::NamedTempFile;
use tokio::sync::Semaphore;

use crate::error::{Error, Result};

pub(crate) use crate::objects::file_digest;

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
    pool: Pool,
    store: LocalFileSystem,
    options: ImageOptions,
    capacity: Arc<Semaphore>,
    workers: Arc<Semaphore>,
}

pub(crate) struct Staged {
    pub id: String,
}

impl Media {
    pub(crate) fn max_upload_bytes(&self) -> usize {
        self.options.max_upload_bytes
    }
    pub(crate) fn new(pool: Pool, root: PathBuf, opts: ImageOptions) -> Result<Self> {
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
        conn: &mut Conn,
        owner_table: &str,
        object: ObjectId,
        stage: &Staged,
    ) -> Result<()> {
        require_transaction(conn)?;
        let claimed = db::query(format!(
            "UPDATE nuages_media SET status = 'linked', expires_at = 0
             WHERE id = ? AND status = 'staged' AND expires_at > {}",
            conn.dialect().now()
        ))
        .bind(&stage.id)
        .execute(&mut *conn)
        .await?;
        if claimed.rows_affected() != 1 {
            return Err(Error::StaleVersion);
        }
        let object = target::register(conn, object).await?;
        Self::retire_current(conn, owner_table, object).await?;
        db::query("INSERT INTO nuages_cover (owner_table, object_id, file_id) VALUES (?, ?, ?)")
            .bind(owner_table)
            .bind(object)
            .bind(&stage.id)
            .execute(conn)
            .await?;
        Ok(())
    }

    pub(crate) async fn detach(
        &self,
        conn: &mut Conn,
        owner_table: &str,
        object: ObjectId,
    ) -> Result<bool> {
        require_transaction(conn)?;
        let Some(object) = target::lookup(conn, object).await? else {
            return Ok(false);
        };
        Self::retire_current(conn, owner_table, object).await
    }

    /// The caller has deleted these owners in this transaction. Attaches
    /// take the same owner locks first. Each linked file belongs to exactly
    /// one cover, so both statements must affect the same number of rows.
    pub(crate) async fn detach_many(
        &self,
        conn: &mut Conn,
        owner_table: &str,
        objects: &[ObjectId],
    ) -> Result<()> {
        require_transaction(conn)?;
        for keys in objects.chunks(512) {
            let links = self.current_many(conn, owner_table, keys).await?;
            if links.is_empty() {
                continue;
            }
            let mut remove =
                db::query("DELETE FROM nuages_cover WHERE owner_table = ? AND file_id IN (")
                    .bind(owner_table);
            let mut retire = db::query(
                "UPDATE nuages_media SET status = 'retired' WHERE status = 'linked' AND id IN (",
            );
            for (i, file) in links.values().enumerate() {
                if i != 0 {
                    remove.push(",");
                    retire.push(",");
                }
                remove.push_bind(file);
                retire.push_bind(file);
            }
            remove.push(")");
            retire.push(")");
            if remove.execute(&mut *conn).await?.rows_affected() != links.len() as u64 {
                return Err(Error::StaleVersion);
            }
            if retire.execute(&mut *conn).await?.rows_affected() != links.len() as u64 {
                return Err(Error::Storage);
            }
        }
        Ok(())
    }

    async fn retire_current(conn: &mut Conn, owner_table: &str, object: i64) -> Result<bool> {
        let id: Option<String> = db::query_scalar(format!(
            "SELECT file_id FROM nuages_cover WHERE owner_table = ? AND object_id = ?{}",
            conn.dialect().for_update()
        ))
        .bind(owner_table)
        .bind(object)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(id) = id else { return Ok(false) };
        let deleted =
            db::query("DELETE FROM nuages_cover WHERE owner_table=? AND object_id=? AND file_id=?")
                .bind(owner_table)
                .bind(object)
                .bind(&id)
                .execute(&mut *conn)
                .await?;
        if deleted.rows_affected() != 1 {
            return Err(Error::StaleVersion);
        }
        let retired = db::query(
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
        conn: &mut Conn,
        owner_table: &str,
        object: ObjectId,
    ) -> Result<Option<String>> {
        Ok(self
            .current_many(conn, owner_table, &[object])
            .await?
            .remove(&object))
    }

    /// Request only the IDs that have already passed the resource scope.
    pub(crate) async fn current_many(
        &self,
        conn: &mut Conn,
        owner_table: &str,
        objects: &[ObjectId],
    ) -> Result<HashMap<ObjectId, String>> {
        // One query per key kind per batch. Ordinary models have only one
        // kind, and integer-only projects have no UUID table to join.
        const INTEGERS: &str =
            "SELECT object_id,file_id FROM nuages_cover WHERE owner_table=? AND object_id IN (";
        const UUIDS: &str = "SELECT t.object_uuid,c.file_id FROM nuages_uuid_target t
             JOIN nuages_cover c ON c.object_id = -t.id
             WHERE t.id > 0 AND c.owner_table=? AND t.object_uuid IN (";
        let mut found = HashMap::new();
        for ids in objects.chunks(512) {
            let mut integers = None;
            let mut uuids = None;
            for object in ids {
                match object {
                    ObjectId::Integer(id) => {
                        batch(&mut integers, INTEGERS, owner_table).push_bind(id.get());
                    }
                    ObjectId::Uuid(id) => {
                        batch(&mut uuids, UUIDS, owner_table).push_bind(id.to_string());
                    }
                }
            }
            if let Some(mut sql) = integers {
                sql.push(")");
                for (id, file) in sql.scalar::<(i64, String)>().fetch_all(&mut *conn).await? {
                    let id = Key::new(id).map_err(|_| Error::Storage)?;
                    found.insert(ObjectId::Integer(id), file);
                }
            }
            if let Some(mut sql) = uuids {
                sql.push(")");
                for (id, file) in sql
                    .scalar::<(String, String)>()
                    .fetch_all(&mut *conn)
                    .await?
                {
                    let id = id.parse().map_err(|_| Error::Storage)?;
                    found.insert(ObjectId::Uuid(id), file);
                }
            }
        }
        Ok(found)
    }
}

fn batch<'a>(
    statement: &'a mut Option<db::Statement>,
    prefix: &'static str,
    owner_table: &str,
) -> &'a mut db::Statement {
    match statement {
        Some(sql) => sql.push(","),
        None => statement.insert(db::query(prefix).bind(owner_table)),
    }
}

fn require_transaction(conn: &Conn) -> Result<()> {
    if !conn.is_in_transaction() {
        return Err(Error::Invalid(
            "attachment changes require a write transaction",
        ));
    }
    Ok(())
}

#[cfg(all(test, feature = "sqlite"))]
mod tests;
