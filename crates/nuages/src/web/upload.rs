//! Strict multipart binding for a single cover. Authorization, origin and
//! request deadlines belong to the dispatcher. A form CSRF token still needs
//! verification after this bounded parse and before image transformation.

use axum::{
    extract::{
        DefaultBodyLimit, FromRequest, Multipart, Request,
        multipart::{Field, MultipartError},
    },
    http::{StatusCode, header},
};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;

use crate::{
    Error, Result,
    input::{self, Fields},
};

// The route's image budget applies only to file bytes. Reserve additional
// transport space for boundaries, part headers, CSRF and the expected version.
const ENVELOPE: usize = 64 * 1024;

pub(super) async fn receive(
    req: Request,
    limit: usize,
    token_in_form: bool,
) -> Result<(Fields, NamedTempFile)> {
    parse(req, limit, token_in_form, None).await
}

pub(super) async fn command(
    req: Request,
    limit: usize,
    body_limit: usize,
) -> Result<(Fields, NamedTempFile)> {
    parse(req, limit, false, Some(body_limit)).await
}
async fn parse(
    mut req: Request,
    limit: usize,
    token_in_form: bool,
    json_limit: Option<usize>,
) -> Result<(Fields, NamedTempFile)> {
    let mut types = req.headers().get_all(header::CONTENT_TYPE).iter();
    let media = types
        .next()
        .ok_or(Error::UnsupportedMedia)?
        .to_str()
        .map_err(|_| Error::Invalid("content type"))?
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    if types.next().is_some() {
        return Err(Error::Invalid("duplicate content type"));
    }
    if !media.eq_ignore_ascii_case("multipart/form-data") {
        return Err(Error::UnsupportedMedia);
    }
    let total = limit
        .checked_add(ENVELOPE)
        .and_then(|n| n.checked_add(json_limit.unwrap_or(0)))
        .ok_or(Error::BodyLimit)?;
    if let Some(length) = req.headers().get(header::CONTENT_LENGTH) {
        let length = length
            .to_str()
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(Error::Invalid("content length"))?;
        if length > total as u64 {
            return Err(Error::BodyLimit);
        }
    }
    // Apply the route limit to the original request. This also counts
    // chunked bodies with no declared Content-Length via Axum's extractor.
    DefaultBodyLimit::max(total).apply(&mut req);
    let mut multipart = Multipart::from_request(req, &())
        .await
        .map_err(|_| Error::Invalid("multipart boundary"))?;
    let mut fields = Fields::new();
    let mut file = None;
    let mut remaining = json_limit.unwrap_or(ENVELOPE);
    while let Some(mut part) = multipart.next_field().await.map_err(parse_error)? {
        if part
            .headers()
            .get_all(header::CONTENT_DISPOSITION)
            .iter()
            .count()
            != 1
        {
            return Err(Error::Invalid("multipart disposition"));
        }
        let key = match part.name() {
            Some("file") if file.is_none() => {
                file = Some(stream_file(part, limit).await?);
                continue;
            }
            Some("file") => return Err(Error::Invalid("duplicate file")),
            Some("data") if json_limit.is_some() => "data",
            Some("version") if json_limit.is_none() => "version",
            Some("csrf") if token_in_form => "csrf",
            _ => return Err(Error::Invalid("unknown multipart field")),
        };
        if fields.contains_key(key) || (json_limit.is_none() && part.file_name().is_some()) {
            return Err(Error::Invalid("invalid multipart field"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = part.chunk().await.map_err(parse_error)? {
            remaining = remaining.checked_sub(chunk.len()).ok_or(Error::BodyLimit)?;
            bytes.extend_from_slice(&chunk);
        }
        let value = String::from_utf8(bytes).map_err(|_| Error::Invalid("multipart utf8"))?;
        fields.insert(key.into(), value.into());
    }
    if json_limit.is_some() {
        let data = input::json(input::required(&fields, "data")?.as_bytes())?;
        return Ok((data, file.ok_or_else(|| Error::field("file", "required"))?));
    }
    if token_in_form && input::required(&fields, "csrf").is_err() {
        return Err(Error::Csrf);
    }
    input::positive_int(input::required(&fields, "version")?)
        .map_err(|_| Error::field("version", "invalid_version"))?;
    Ok((
        fields,
        file.ok_or_else(|| Error::field("file", "required"))?,
    ))
}

async fn stream_file(mut part: Field<'_>, mut remaining: usize) -> Result<NamedTempFile> {
    let temporary = tokio::task::spawn_blocking(NamedTempFile::new)
        .await
        .map_err(|_| Error::Internal)?
        .map_err(|_| Error::Unavailable)?;
    // Keep the original handle. The TempPath guard unlinks it on every error
    // or cancellation path, including while an async write is outstanding.
    let (file, path) = temporary.into_parts();
    let mut output = tokio::fs::File::from_std(file);
    let mut empty = true;
    while let Some(chunk) = part.chunk().await.map_err(parse_error)? {
        remaining = remaining.checked_sub(chunk.len()).ok_or(Error::BodyLimit)?;
        empty &= chunk.is_empty();
        output
            .write_all(&chunk)
            .await
            .map_err(|_| Error::Unavailable)?;
    }
    if empty {
        return Err(Error::field("file", "required"));
    }
    output.flush().await.map_err(|_| Error::Unavailable)?;
    Ok(NamedTempFile::from_parts(output.into_std().await, path))
}

fn parse_error(err: MultipartError) -> Error {
    match err.status() {
        StatusCode::PAYLOAD_TOO_LARGE => Error::BodyLimit,
        status if status.is_server_error() => Error::Unavailable,
        _ => Error::Invalid("malformed multipart"),
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use std::io::{Read, Seek};

    use super::*;

    fn multipart(parts: &[(&str, &[u8])]) -> Request {
        let mut bytes = Vec::new();
        for (name, value) in parts {
            let filename = if *name == "file" {
                "; filename=\"../../client.file\""
            } else {
                ""
            };
            bytes.extend_from_slice(
                format!(
                    "--part\r\nContent-Disposition: form-data; name=\"{name}\"{filename}\r\n\r\n"
                )
                .as_bytes(),
            );
            bytes.extend_from_slice(value);
            bytes.extend_from_slice(b"\r\n");
        }
        bytes.extend_from_slice(b"--part--\r\n");
        Request::builder()
            .method("POST")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=part")
            .body(Body::from(bytes))
            .unwrap()
    }

    #[tokio::test]
    async fn route_limit_counts_file_and_envelope_without_content_length() -> Result<()> {
        let payload = vec![42; 2 * 1024 * 1024 + 1];
        let request = || multipart(&[("file", &payload), ("csrf", b"form"), ("version", b"8")]);
        let (input, mut file) = receive(request(), payload.len(), true).await?;
        assert_eq!(input["version"], "8");
        assert_eq!(input["csrf"], "form");
        file.rewind()?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        assert!(bytes == payload);
        assert!(matches!(
            receive(request(), payload.len() - 1, true).await,
            Err(Error::BodyLimit)
        ));
        let oversized = multipart(&[("file", b"x"), ("version", &vec![b'1'; ENVELOPE])]);
        assert!(matches!(
            receive(oversized, 1, false).await,
            Err(Error::BodyLimit)
        ));
        Ok(())
    }

    #[tokio::test]
    async fn multipart_shape_is_strict_and_api_tokens_stay_in_headers() {
        let file = ("file", b"image".as_slice());
        let version = ("version", b"2".as_slice());
        for request in [
            multipart(&[file, file, version]),
            multipart(&[file, version, version]),
            multipart(&[file, version, ("csrf", b"unexpected")]),
            multipart(&[file, version, ("author", b"7")]),
            multipart(&[file, ("version", &[0xff])]),
        ] {
            assert!(matches!(
                receive(request, 16, false).await,
                Err(Error::Invalid(_))
            ));
        }
        assert!(matches!(
            receive(multipart(&[file, version]), 16, true).await,
            Err(Error::Csrf)
        ));
        for request in [
            multipart(&[file]),
            multipart(&[version]),
            multipart(&[file, ("version", b"0")]),
        ] {
            assert!(matches!(
                receive(request, 16, false).await,
                Err(Error::Validation(_))
            ));
        }
    }
}
