//! Limit the original body (including chunked requests) before parsing fields.
use crate::{Error, Result};
use axum::{
    extract::{DefaultBodyLimit, FromRequest, Multipart, Request, multipart::MultipartError},
    http::{StatusCode, header},
};

// Boundaries, part headers, CSRF and revision are separate from uploaded bytes.
pub(crate) const ENVELOPE: usize = 64 * 1024;

pub(crate) async fn open(mut req: Request, payload: usize) -> Result<Multipart> {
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
    let total = payload.checked_add(ENVELOPE).ok_or(Error::BodyLimit)?;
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
    Multipart::from_request(req, &())
        .await
        .map_err(|_| Error::Invalid("multipart boundary"))
}

pub(crate) fn parse_error(err: MultipartError) -> Error {
    match err.status() {
        StatusCode::PAYLOAD_TOO_LARGE => Error::BodyLimit,
        status if status.is_server_error() => Error::Unavailable,
        _ => Error::Invalid("malformed multipart"),
    }
}
