//! Keep one request's retained payload bounded. Only the application
//! declares document sizes. A larger body spills to an anonymous file.
use futures_util::{
    Stream, StreamExt, TryStreamExt,
    stream::{self, BoxStream},
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek, Write},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::OwnedSemaphorePermit,
};

use super::Record;
use crate::{Error, Result};

pub(super) const BLOCK: usize = 64 * 1024;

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

    fn reader(self) -> Reader {
        match self {
            Self::Memory(bytes) => Box::new(Cursor::new(bytes)),
            Self::Disk(file) => Box::new(tokio::fs::File::from_std(file)),
        }
    }
}

pub(super) struct Buffer {
    limit: usize,
    bytes: Vec<u8>,
    disk: Option<tokio::fs::File>,
}

impl Buffer {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            bytes: Vec::new(),
            disk: None,
        }
    }

    pub(super) async fn append(&mut self, chunk: &[u8]) -> Result<()> {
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
                self.bytes.extend_from_slice(chunk);
                return Ok(());
            }
            let bytes = std::mem::take(&mut self.bytes);
            let file = tokio::task::spawn_blocking(move || {
                let mut file = tempfile::tempfile()?;
                file.write_all(&bytes)?;
                Ok::<_, io::Error>(file)
            })
            .await
            .map_err(|_| Error::Internal)?
            .map_err(|_| Error::Unavailable)?;
            let mut file = tokio::fs::File::from_std(file);
            file.set_max_buf_size(BLOCK);
            self.disk = Some(file);
        }
        self.disk
            .as_mut()
            .ok_or(Error::Internal)?
            .write_all(chunk)
            .await
            .map_err(|_| Error::Unavailable)
    }

    pub(super) async fn finish(self) -> Result<Payload> {
        let Some(mut file) = self.disk else {
            return Ok(Payload::Memory(self.bytes));
        };
        file.flush().await.map_err(|_| Error::Unavailable)?;
        file.rewind().await.map_err(|_| Error::Unavailable)?;
        Ok(Payload::Disk(file.into_std().await))
    }
}

type Reader = Box<dyn AsyncRead + Send + Unpin>;

pub(super) struct Chunks {
    source: Reader,
    proofs: Option<Reader>,
    remaining: usize,
}

impl Chunks {
    pub(super) fn new(source: Payload, size: usize) -> Self {
        Self {
            source: source.reader(),
            proofs: None,
            remaining: size,
        }
    }

    /// Verify the entire local object before the second access check.
    /// Keep its open descriptor instead of copying it to another large
    /// temporary file. Authenticate each block again before releasing it
    /// so in-place changes after the first pass cannot leak changed bytes.
    pub(super) async fn local(mut file: File, record: &Record, threshold: usize) -> Result<Self> {
        let remaining = usize::try_from(record.size).map_err(|_| Error::Storage)?;
        let expected = record.digest;
        // Dropping a spawn_blocking JoinHandle does not stop its worker.
        // A disconnected request should not finish hashing a huge object.
        let (cancelled, live) = tokio::sync::oneshot::channel::<()>();
        let (file, proofs) = tokio::task::spawn_blocking(move || {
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
            Ok((file, proofs.into_inner()))
        })
        .await
        .map_err(|_| Error::Internal)?
        .map_err(|_| Error::Unavailable)?;
        drop(live);
        let proofs: Reader = match proofs {
            tempfile::SpooledData::InMemory(cursor) => Box::new(cursor),
            tempfile::SpooledData::OnDisk(file) => Box::new(tokio::fs::File::from_std(file)),
        };
        Ok(Self {
            source: Payload::Disk(file).reader(),
            proofs: Some(proofs),
            remaining,
        })
    }

    pub(super) fn stream(
        self,
        permit: Option<OwnedSemaphorePermit>,
    ) -> impl Stream<Item = Result<Vec<u8>>> + Send + 'static {
        stream::try_unfold((self, permit), |(mut reader, permit)| async move {
            if reader.remaining == 0 {
                return Ok(None);
            }
            let mut bytes = vec![0; BLOCK.min(reader.remaining)];
            reader
                .source
                .read_exact(&mut bytes)
                .await
                .map_err(|_| Error::Unavailable)?;
            if let Some(proofs) = &mut reader.proofs {
                let mut expected = [0; 32];
                proofs
                    .read_exact(&mut expected)
                    .await
                    .map_err(|_| Error::Unavailable)?;
                if Sha256::digest(&bytes)[..] != expected {
                    return Err(Error::Unavailable);
                }
            }
            reader.remaining -= bytes.len();
            Ok(Some((bytes, (reader, permit))))
        })
    }
}

/// A single verified, authorized attachment. Dropping it closes the file
/// and releases the transfer permit. It does not retain a DB connection.
pub struct AttachmentStream {
    pub id: String,
    pub slot: String,
    pub name: String,
    pub size: u64,
    chunks: BoxStream<'static, Result<Vec<u8>>>,
}

impl AttachmentStream {
    pub(super) fn new(file: &Record, chunks: Chunks, permit: OwnedSemaphorePermit) -> Self {
        Self {
            id: file.id.clone(),
            slot: file.slot.clone(),
            name: file.name.clone(),
            size: file.size as u64,
            chunks: chunks.stream(Some(permit)).boxed(),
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
