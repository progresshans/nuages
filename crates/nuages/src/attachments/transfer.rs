//! Keep one request's retained payload bounded. Only the application
//! declares document sizes. A larger body spills to an anonymous file.
use axum::body::Bytes;
use futures_util::{
    Stream, StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, Write},
    sync::Arc,
};
use tokio::sync::OwnedSemaphorePermit;

use super::Record;
use crate::{Error, Result};

pub(super) const BLOCK: usize = 64 * 1024;

// One admission per transfer, including its detached work. Dropping a
// JoinHandle cannot cancel an already-running filesystem operation.
pub(super) type Permit = Arc<OwnedSemaphorePermit>;

pub(super) async fn disk_io<T: Send + 'static>(
    permit: &Permit,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T> {
    let held = permit.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = held;
        work()
    })
    .await
    .map_err(|_| Error::Internal)?
    .map_err(|_| Error::Unavailable)
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Validation {
    pub whole: Option<fn(&str, &[u8]) -> Result<()>>,
    pub read: Option<fn(&str, &mut dyn io::BufRead) -> Result<()>>,
}

impl Validation {
    pub(super) fn enabled(&self) -> bool {
        self.whole.is_some() || self.read.is_some()
    }
}

pub(crate) enum Payload {
    Memory(Vec<u8>),
    Disk(File),
}

impl From<Vec<u8>> for Payload {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Memory(bytes)
    }
}

impl Payload {
    pub(crate) fn resident(&self) -> usize {
        match self {
            Self::Memory(bytes) => bytes.capacity(),
            Self::Disk(_) => 0,
        }
    }

    /// Explicit whole-buffer validators still receive precisely one file
    /// at a time. A reader may stop after any prefix. Rewind before publish.
    pub(super) fn validate(&mut self, name: &str, check: Validation) -> Result<()> {
        match self {
            Self::Memory(bytes) => {
                if let Some(read) = check.read {
                    read(name, &mut bytes.as_slice())?;
                }
                if let Some(whole) = check.whole {
                    whole(name, bytes)?;
                }
            }
            Self::Disk(file) => {
                if let Some(read) = check.read {
                    read(name, &mut BufReader::new(&mut *file))?;
                    file.rewind()?;
                }
                if let Some(whole) = check.whole {
                    let mut bytes = Vec::new();
                    file.read_to_end(&mut bytes)?;
                    whole(name, &bytes)?;
                    file.rewind()?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn write_to(self, target: &mut File) -> io::Result<u64> {
        match self {
            Self::Memory(bytes) => {
                target.write_all(&bytes)?;
                Ok(bytes.len() as u64)
            }
            Self::Disk(mut file) => io::copy(&mut file, target),
        }
    }
}

pub(super) struct Buffer {
    limit: usize,
    bytes: Vec<u8>,
    disk: Option<File>,
    permit: Permit,
}

impl Buffer {
    pub(super) fn new(limit: usize, permit: &Permit) -> Self {
        Self {
            limit,
            bytes: Vec::new(),
            disk: None,
            permit: permit.clone(),
        }
    }

    pub(super) async fn append(&mut self, chunk: Bytes) -> Result<()> {
        if self.disk.is_none() {
            let len = self
                .bytes
                .len()
                .checked_add(chunk.len())
                .ok_or(Error::BodyLimit)?;
            if len <= self.limit {
                if len > self.bytes.capacity() {
                    let target = len
                        .max(self.bytes.capacity().saturating_mul(2))
                        .min(self.limit);
                    self.bytes
                        .try_reserve_exact(target - self.bytes.len())
                        .map_err(|_| Error::Unavailable)?;
                }
                self.bytes.extend_from_slice(&chunk);
                return Ok(());
            }
        }
        // Keep the permit with the actual write, including the initial
        // spill. Passing an owned frame avoids another payload copy.
        let bytes = std::mem::take(&mut self.bytes);
        let disk = self.disk.take();
        self.disk = Some(
            disk_io(&self.permit, move || {
                let mut file = match disk {
                    Some(file) => file,
                    None => tempfile::tempfile()?,
                };
                file.write_all(&bytes)?;
                file.write_all(&chunk)?;
                Ok(file)
            })
            .await?,
        );
        Ok(())
    }

    pub(super) async fn finish(self) -> Result<Payload> {
        let Some(mut file) = self.disk else {
            return Ok(Payload::Memory(self.bytes));
        };
        disk_io(&self.permit, move || {
            file.rewind()?;
            Ok(Payload::Disk(file))
        })
        .await
    }
}

pub(super) struct Chunks {
    source: Payload,
    proofs: Option<tempfile::SpooledTempFile>,
    remaining: usize,
}

impl Chunks {
    pub(super) fn new(source: Payload, size: usize) -> Self {
        Self {
            source,
            proofs: None,
            remaining: size,
        }
    }

    /// Verify the entire local object before the second access check.
    /// Keep its open descriptor instead of copying it to another large
    /// temporary file. Authenticate each block again before releasing it
    /// so in-place changes after the first pass cannot leak changed bytes.
    pub(super) async fn local(
        mut file: File,
        record: &Record,
        threshold: usize,
        permit: &Permit,
    ) -> Result<Self> {
        let remaining = usize::try_from(record.size).map_err(|_| Error::Storage)?;
        let expected = record.digest;
        // Dropping a spawn_blocking JoinHandle does not stop its worker.
        // A disconnected request should not finish hashing a huge object.
        let (cancelled, live) = tokio::sync::oneshot::channel::<()>();
        let (file, proofs) = disk_io(permit, move || {
            let mut proofs = tempfile::spooled_tempfile(threshold);
            let mut digest = Sha256::new();
            let mut bytes = vec![0; BLOCK.min(remaining)];
            let mut left = remaining;
            while left != 0 {
                if cancelled.is_closed() {
                    return Err(io::Error::other("attachment read cancelled"));
                }
                let part = &mut bytes[..left.min(BLOCK)];
                file.read_exact(part)?;
                digest.update(&*part);
                proofs.write_all(&Sha256::digest(&*part))?;
                left -= part.len();
            }
            if file.read(&mut [0; 1])? != 0 || digest.finalize()[..] != expected {
                return Err(io::Error::other("attachment changed"));
            }
            file.rewind()?;
            proofs.rewind()?;
            Ok((file, proofs))
        })
        .await?;
        drop(live);
        Ok(Self {
            source: Payload::Disk(file),
            proofs: Some(proofs),
            remaining,
        })
    }

    fn next_block(mut self) -> io::Result<(Self, Vec<u8>)> {
        let size = BLOCK.min(self.remaining);
        let bytes = match &mut self.source {
            Payload::Memory(bytes) => {
                let start = bytes
                    .len()
                    .checked_sub(self.remaining)
                    .ok_or_else(|| io::Error::other("short attachment read"))?;
                if size == bytes.len() {
                    std::mem::take(bytes)
                } else {
                    bytes[start..start + size].to_vec()
                }
            }
            Payload::Disk(file) => {
                let mut bytes = vec![0; size];
                file.read_exact(&mut bytes)?;
                if let Some(proofs) = &mut self.proofs {
                    let mut expected = [0; 32];
                    proofs.read_exact(&mut expected)?;
                    if Sha256::digest(&bytes)[..] != expected {
                        return Err(io::Error::other("attachment changed"));
                    }
                }
                bytes
            }
        };
        self.remaining -= size;
        Ok((self, bytes))
    }

    pub(super) fn stream(
        self,
        permit: Permit,
    ) -> impl Stream<Item = Result<Vec<u8>>> + Send + 'static {
        stream::try_unfold((self, permit), |(reader, permit)| async move {
            if reader.remaining == 0 {
                return Ok(None);
            }
            let (reader, bytes) = if matches!(reader.source, Payload::Disk(_)) {
                disk_io(&permit, move || reader.next_block()).await?
            } else {
                reader.next_block().map_err(|_| Error::Unavailable)?
            };
            Ok(Some((bytes, (reader, permit))))
        })
    }
}

/// A single verified, authorized attachment. Dropping it stops further
/// reads. Any in-flight block releases its permit when its I/O finishes.
/// It does not retain a DB connection.
pub struct AttachmentStream {
    pub id: String,
    pub slot: String,
    pub name: String,
    pub size: u64,
    chunks: BoxStream<'static, Result<Vec<u8>>>,
}

impl AttachmentStream {
    pub(super) fn new(file: &Record, chunks: Chunks, permit: Permit) -> Self {
        Self {
            id: file.id.clone(),
            slot: file.slot.clone(),
            name: file.name.clone(),
            size: file.size as u64,
            chunks: chunks.stream(permit).boxed(),
        }
    }

    /// Read the next verified block. Always distinguish an error from EOF.
    pub async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        self.chunks.try_next().await
    }

    /// Transfer ownership to an on-demand response or other stream consumer.
    pub fn into_chunks(self) -> impl Stream<Item = Result<Vec<u8>>> + Send + 'static {
        self.chunks
    }
}
