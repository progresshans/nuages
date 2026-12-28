//! Versioned document slots. Reads are always mediated by the owning
//! resource. Neither storage credentials nor object keys are application data.
mod ledger;
mod provider;
mod transfer;
mod upload;

use futures_util::future::BoxFuture;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};
use tokio::sync::Semaphore;

use crate::{Application, Error, Result, app::Runtime, auth::Actor, db::Pool};
pub(crate) use ledger::{Batch, Record};
pub use provider::FileStorage;
pub use transfer::AttachmentStream;
use transfer::{Permit, Validation};
pub(crate) use upload::Uploads;

pub(crate) const SCHEMA: &str = include_str!("attachments/schema.sql");

/// Files submitted under one field replace that slot as a group. Omitting
/// the field preserves its contents. Read access always requires the owner's
/// normal scope; writes additionally require edit access and a version.
pub struct Attachment<M> {
    pub(crate) limits: Limits,
    pub(crate) label: &'static str,
    pub(crate) read: fn(&M, Option<&Actor>) -> bool,
    write: fn(&M, &Actor) -> bool,
    pub(crate) validation: Validation,
}

impl<M> Attachment<M> {
    /// Set the multipart field name, maximum number of documents in this
    /// slot, byte budget per document, and additional read policy.
    pub fn new(
        slot: &'static str,
        max_count: u16,
        max_bytes: usize,
        read: fn(&M, Option<&Actor>) -> bool,
    ) -> Self {
        Self {
            limits: Limits {
                slot,
                max_count,
                max_bytes,
            },
            label: slot,
            read,
            write: |_, _| true,
            validation: Validation::default(),
        }
    }

    pub fn label(mut self, text: &'static str) -> Self {
        self.label = text;
        self
    }

    /// Further restrict the users who can replace or remove this slot.
    pub fn allow_write(mut self, allowed: fn(&M, &Actor) -> bool) -> Self {
        self.write = allowed;
        self
    }

    /// Optional application check on the filename and original bytes.
    /// This materializes one complete document, even if it spilled to
    /// disk. For a bounded-memory check, use [Self::validate_reader].
    /// Never trust the client-supplied MIME type or filename as proof of type.
    pub fn validate(mut self, check: fn(&str, &[u8]) -> Result<()>) -> Self {
        self.validation.whole = Some(check);
        self
    }

    /// Validate a document after permissions and the submitted revision
    /// have passed. The reader starts at byte zero and need not be drained.
    /// Both checks run if [Self::validate] is also configured.
    pub fn validate_reader(
        mut self,
        check: fn(&str, &mut dyn std::io::BufRead) -> Result<()>,
    ) -> Self {
        self.validation.read = Some(check);
        self
    }

    pub(crate) fn writable(&self, row: &M, actor: &Actor) -> bool {
        (self.read)(row, Some(actor)) && (self.write)(row, actor)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub slot: &'static str,
    pub max_count: u16,
    pub max_bytes: usize,
}

/// A reference for trusted background jobs. Supply the committed revision
/// this delivery belongs to, not a revision fetched after the job started.
#[derive(Clone, Copy)]
pub struct AttachmentRef<'a> {
    pub resource: &'a str,
    pub owner: &'a str,
    pub version: i64,
    pub slot: &'a str,
    pub organization: Option<&'a str>,
}

/// An authorized document, without the provider's object key. Treat the
/// name and contents as untrusted input even after checking permissions.
pub struct AttachedFile {
    pub id: String,
    pub slot: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

pub(crate) trait Reader: Send + Sync {
    fn read<'a>(
        &'a self,
        state: &'a Runtime,
        account_id: i64,
        reference: AttachmentRef<'a>,
        file_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<AttachedFile>>>;
    fn stream<'a>(
        &'a self,
        state: &'a Runtime,
        account_id: i64,
        reference: AttachmentRef<'a>,
        file_id: &'a str,
    ) -> BoxFuture<'a, Result<AttachmentStream>>;
}

#[derive(Clone)]
struct Registration {
    reader: Arc<dyn Reader>,
    fields: Vec<Limits>,
    payload: usize,
}

#[derive(Default)]
pub(crate) struct Config {
    pub options: FileStorage,
    resources: HashMap<&'static str, Registration>,
    slots: HashSet<(&'static str, &'static str)>,
}

impl Config {
    pub(crate) fn register<M>(
        &mut self,
        table: &'static str,
        name: &'static str,
        slots: &[Attachment<M>],
        reader: Arc<dyn Reader>,
    ) -> Result<()> {
        let mut payload = 0usize;
        for slot in slots {
            let Limits {
                slot: field,
                max_count,
                max_bytes,
            } = slot.limits;
            if field.is_empty()
                || field.len() > 64
                || !field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || matches!(field, "version" | "csrf")
                || slot.label.trim().is_empty()
                || max_count == 0
                || max_bytes == 0
                || !self.slots.insert((table, field))
            {
                return Err(Error::Schema(format!(
                    "invalid or duplicate attachment slot on {name}"
                )));
            }
            payload = max_bytes
                .checked_mul(usize::from(max_count))
                .and_then(|bytes| payload.checked_add(bytes))
                .filter(|v| *v <= isize::MAX as usize - crate::web::multipart::ENVELOPE)
                .ok_or_else(|| Error::Schema("attachment byte budget overflow".into()))?;
        }
        self.resources.insert(
            name,
            Registration {
                reader,
                fields: slots.iter().map(|s| s.limits).collect(),
                payload,
            },
        );
        Ok(())
    }

    pub(crate) fn enabled(&self) -> bool {
        !self.resources.is_empty()
    }

    pub(crate) fn open(&self, root: &Path, pool: Pool) -> Result<Option<Files>> {
        if !self.enabled() {
            return Ok(None);
        }
        Ok(Some(Files {
            store: self.options.open(root)?,
            pool,
            registrations: self.resources.clone(),
            capacity: Arc::new(Semaphore::new(usize::from(self.options.max_concurrent))),
            ttl: i64::from(self.options.staging_ttl_secs),
            memory_threshold: self.options.memory_threshold,
        }))
    }
}

pub(crate) struct Files {
    store: provider::Store,
    pool: Pool,
    registrations: HashMap<&'static str, Registration>,
    capacity: Arc<Semaphore>,
    ttl: i64,
    memory_threshold: usize,
}

impl Files {
    fn acquire(&self) -> Result<Permit> {
        self.capacity
            .clone()
            .try_acquire_owned()
            .map(Arc::new)
            .map_err(|_| Error::Unavailable)
    }

    pub(crate) async fn stream(&self, records: &[Record]) -> Result<AttachmentStream> {
        let [file] = records else {
            return Err(Error::NotFound);
        };
        let permit = self.acquire()?;
        let chunks = self
            .store
            .chunks(file, self.memory_threshold, &permit)
            .await?;
        Ok(AttachmentStream::new(file, chunks, permit))
    }

    pub(crate) async fn load(&self, records: &[Record]) -> Result<Vec<AttachedFile>> {
        let permit = self.acquire()?;
        let mut output = Vec::new();
        for file in records {
            output.push(AttachedFile {
                id: file.id.clone(),
                slot: file.slot.clone(),
                name: file.name.clone(),
                bytes: self.store.read(file, &permit).await?,
            });
        }
        Ok(output)
    }
}

impl Runtime {
    pub(crate) fn files(&self) -> Result<&Files> {
        self.files.as_ref().ok_or(Error::NotFound)
    }

    fn file_reader(&self, name: &str) -> Result<&dyn Reader> {
        self.files()?
            .registrations
            .get(name)
            .map(|r| r.reader.as_ref())
            .ok_or(Error::NotFound)
    }

    pub(crate) async fn attachments_for(
        &self,
        account_id: i64,
        reference: AttachmentRef<'_>,
    ) -> Result<Vec<AttachedFile>> {
        self.file_reader(reference.resource)?
            .read(self, account_id, reference, None)
            .await
    }
}

impl Application {
    /// Resolve the active account, current organization membership, resource
    /// scope, slot and revision before and after reading the objects.
    pub async fn attachments_for(
        &self,
        account_id: i64,
        reference: AttachmentRef<'_>,
    ) -> Result<Vec<AttachedFile>> {
        self.state.attachments_for(account_id, reference).await
    }

    /// Open one expected file without collecting its body. The same
    /// account, membership, resource, slot and revision checks as
    /// [Self::attachment_for] run before and after storage verification.
    pub async fn attachment_stream_for(
        &self,
        account_id: i64,
        reference: AttachmentRef<'_>,
        file_id: &str,
    ) -> Result<AttachmentStream> {
        self.state
            .file_reader(reference.resource)?
            .stream(&self.state, account_id, reference, file_id)
            .await
    }

    /// Resolve one expected file. Never substitutes a newer replacement.
    pub async fn attachment_for(
        &self,
        account_id: i64,
        reference: AttachmentRef<'_>,
        file_id: &str,
    ) -> Result<AttachedFile> {
        self.state
            .file_reader(reference.resource)?
            .read(&self.state, account_id, reference, Some(file_id))
            .await?
            .pop()
            .ok_or(Error::NotFound)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests;
