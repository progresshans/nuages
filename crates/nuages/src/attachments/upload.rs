//! Share one memory allowance across all document parts. Spilling to an
//! anonymous file never publishes an object or bypasses the ledger.
use axum::{
    body::{Body, Bytes},
    extract::Request,
    http::header,
};
use futures_util::{StreamExt, stream};
use sha2::{Digest, Sha256};
use std::task::Poll;
use tokio::sync::OwnedSemaphorePermit;

use super::{
    Files, Record,
    transfer::{Buffer, Payload, Validation},
};
use crate::{
    Error, Result,
    input::{self, Fields},
    objects::random,
    web::multipart::{self, ENVELOPE, parse_error},
};

pub(crate) struct Uploads {
    pub records: Vec<Record>,
    pub data: Vec<Payload>,
    pub(super) _permit: OwnedSemaphorePermit,
}

impl Uploads {
    pub(crate) async fn validate(mut self, checks: Vec<Validation>) -> Result<Self> {
        if checks.len() != self.records.len() || self.data.len() != self.records.len() {
            return Err(Error::Internal);
        }
        if !checks.iter().any(Validation::enabled) {
            return Ok(self);
        }
        tokio::task::spawn_blocking(move || {
            for ((file, data), check) in self.records.iter().zip(&mut self.data).zip(checks) {
                data.validate(&file.name, check)?;
            }
            Ok(self)
        })
        .await
        .map_err(|_| Error::Internal)?
    }
}

pub(super) fn valid_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.trim() == name
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains(['/', '\\', ':', '"'])
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

// The multipart parser consumes every immediately-ready frame before
// yielding a field chunk. Bound that read-ahead even for a fully buffered
// client or an eager producer. Axum still enforces the total body limit.
fn paced(body: Body) -> Body {
    let mut source = body.into_data_stream();
    let mut frame = Bytes::new();
    let mut budget = super::transfer::BLOCK;
    Body::from_stream(stream::poll_fn(move |cx| {
        if budget == 0 {
            budget = super::transfer::BLOCK;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        if frame.is_empty() {
            match source.poll_next_unpin(cx) {
                Poll::Ready(Some(Ok(next))) => frame = next,
                other => return other,
            }
        }
        let chunk = frame.split_to(frame.len().min(budget));
        budget -= chunk.len().max(1);
        Poll::Ready(Some(Ok(chunk)))
    }))
}

impl Files {
    pub(crate) async fn receive(
        &self,
        request: Request,
        resource: &str,
        form: bool,
    ) -> Result<(Fields, Uploads)> {
        let registration = self.registrations.get(resource).ok_or(Error::Internal)?;
        let mut files = Uploads {
            records: vec![],
            data: vec![],
            _permit: self
                .capacity
                .clone()
                .try_acquire_owned()
                .map_err(|_| Error::Unavailable)?,
        };
        let mut parts = multipart::open(request.map(paced), registration.payload).await?;
        let mut fields = Fields::new();
        let mut budget = ENVELOPE;
        let mut memory = self.memory_threshold;
        let mut counts = std::collections::HashMap::<&str, u16>::new();
        while let Some(mut part) = parts.next_field().await.map_err(parse_error)? {
            if part
                .headers()
                .get_all(header::CONTENT_DISPOSITION)
                .iter()
                .count()
                != 1
            {
                return Err(Error::Invalid("multipart disposition"));
            }
            let field = part
                .name()
                .ok_or(Error::Invalid("unnamed file field"))?
                .to_owned();
            if field == "version" || form && field == "csrf" {
                if part.file_name().is_some() || fields.contains_key(&field) {
                    return Err(Error::Invalid("duplicate or invalid multipart field"));
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = part.chunk().await.map_err(parse_error)? {
                    budget = budget.checked_sub(chunk.len()).ok_or(Error::BodyLimit)?;
                    bytes.extend_from_slice(&chunk);
                }
                let value =
                    String::from_utf8(bytes).map_err(|_| Error::Invalid("multipart utf8"))?;
                fields.insert(field, value.into());
                continue;
            }
            let limit = registration
                .fields
                .iter()
                .find(|l| l.slot == field)
                .ok_or(Error::Invalid("unknown file slot"))?;
            let name = part
                .file_name()
                .ok_or(Error::Invalid("missing filename"))?
                .to_owned();
            // Browsers submit an empty part for a file picker left untouched.
            if form && name.is_empty() {
                while let Some(chunk) = part.chunk().await.map_err(parse_error)? {
                    if !chunk.is_empty() {
                        return Err(Error::Invalid("missing filename"));
                    }
                }
                continue;
            }
            if !valid_filename(&name) {
                return Err(Error::field(&field, "invalid_filename"));
            }
            let count = counts.entry(limit.slot).or_default();
            if *count >= limit.max_count {
                return Err(Error::field(&field, "too_many_files"));
            }
            *count += 1;
            let mut remaining = limit.max_bytes;
            let mut buffer = Buffer::new(memory);
            let mut hash = Sha256::new();
            while let Some(chunk) = part.chunk().await.map_err(parse_error)? {
                remaining = remaining.checked_sub(chunk.len()).ok_or(Error::BodyLimit)?;
                hash.update(&chunk);
                buffer.append(&chunk).await?;
            }
            let size = limit.max_bytes - remaining;
            if size == 0 {
                return Err(Error::field(&field, "required"));
            }
            files.records.push(Record {
                slot: field,
                name,
                id: hex::encode(random::<16>()?),
                key: random()?,
                size: size as i64,
                digest: hash.finalize().into(),
            });
            let payload = buffer.finish().await?;
            memory = memory.saturating_sub(payload.resident());
            files.data.push(payload);
        }
        if form && input::required(&fields, "csrf").is_err() {
            return Err(Error::Csrf);
        }
        if files.records.is_empty() {
            return Err(Error::field("files", "required"));
        }
        Ok((fields, files))
    }
}
