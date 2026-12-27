//! Optional If-None-Match on a validated, authorized JSON response. The
//! representation can depend on the current account, field masks and locale.
use super::Response;
use crate::{Error, Result};
use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, HeaderValue, StatusCode, header},
};
use sha2::{Digest, Sha256};

pub(super) struct Condition(Vec<HeaderValue>);

impl Condition {
    pub(super) fn capture(headers: &HeaderMap) -> Self {
        Self(
            headers
                .get_all(header::IF_NONE_MATCH)
                .iter()
                .cloned()
                .collect(),
        )
    }

    // RFC 9110 sections 8.8.3 and 13.1.2. Compare opaque bytes weakly.
    // Quoted entity tags can include commas. Ignore a malformed condition
    // in full, including one with junk after an otherwise matching tag.
    fn matches(&self, tag: &[u8]) -> bool {
        if let [only] = self.0.as_slice()
            && only.as_bytes().trim_ascii() == b"*"
        {
            return true;
        }
        let mut found = false;
        for line in &self.0 {
            let mut list = line.as_bytes().trim_ascii();
            while !list.is_empty() {
                if let Some(rest) = list.strip_prefix(b",") {
                    list = rest.trim_ascii_start();
                    continue;
                }
                let item = list.strip_prefix(b"W/").unwrap_or(list);
                let Some(opaque) = item.strip_prefix(b"\"") else {
                    return false;
                };
                let Some(end) = opaque.iter().position(|&b| b == b'"') else {
                    return false;
                };
                let value = &opaque[..end];
                if value.iter().any(|&b| b <= b' ' || b == 0x7f) {
                    return false;
                }
                found |= value == tag;
                list = opaque[end + 1..].trim_ascii_start();
                if !list.is_empty() && !list.starts_with(b",") {
                    return false;
                }
            }
        }
        found
    }

    pub(super) async fn apply(self, mut response: Response) -> Result<Response> {
        let http = &mut response.0;
        if http.status() == StatusCode::NOT_MODIFIED {
            // Only a validated 200 can become a 304.
            return Err(Error::Internal);
        }
        if http.status() != StatusCode::OK {
            return Ok(response);
        }
        if http.headers().contains_key(header::ETAG) {
            return Err(Error::Internal);
        }
        // Response::json has already serialized the complete representation.
        // This path never accepts a streaming file or serializes the DTO twice.
        let body = std::mem::replace(http.body_mut(), Body::empty());
        let bytes = to_bytes(body, usize::MAX)
            .await
            .map_err(|_| Error::Internal)?;
        let tag = hex::encode(Sha256::digest(&bytes));
        let value = HeaderValue::from_str(&format!(r#"W/"{tag}""#)).map_err(|_| Error::Internal)?;
        http.headers_mut().insert(header::ETAG, value);
        if self.matches(tag.as_bytes()) {
            *http.status_mut() = StatusCode::NOT_MODIFIED;
            let headers = http.headers_mut();
            headers.remove(header::CONTENT_TYPE);
            headers.remove(header::CONTENT_DISPOSITION);
            // Axum would infer 0 from the empty body. A 304 Content-Length
            // describes the equivalent 200 representation (RFC 9110 §8.6).
            headers.insert(
                header::CONTENT_LENGTH,
                HeaderValue::from(bytes.len() as u64),
            );
        } else {
            *http.body_mut() = Body::from(bytes);
        }
        Ok(response)
    }
}
