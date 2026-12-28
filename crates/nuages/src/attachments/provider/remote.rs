//! Large objects use a single signed conditional PUT. The public multipart
//! completion API overwrites existing objects and cannot replace this guard.
//! The credential provider and request signing stay with object_store.
use super::{Chunks, Payload, Permit, Record};
use crate::{Error, Result};
use axum::http::{Method, Request, StatusCode, header};
use futures_util::TryStreamExt;
use object_store::{
    aws::{AmazonS3, AwsAuthorizer},
    client::HttpRequestBody,
    path::Path,
};
use std::time::Duration;

pub(in crate::attachments) struct S3 {
    pub(super) client: AmazonS3,
    upload: reqwest::Client,
    bucket_url: String,
    region: String,
}

impl S3 {
    pub(super) fn new(client: AmazonS3, bucket_url: &str, region: &str) -> Result<Self> {
        // Match object_store's connection and request deadlines. Only the
        // validated path-style endpoint may receive a signed PUT.
        let upload = reqwest::Client::builder()
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Error::Schema("could not configure S3 uploads".into()))?;
        Ok(Self {
            client,
            upload,
            bucket_url: bucket_url.into(),
            region: region.into(),
        })
    }

    pub(super) async fn put_stream(
        &self,
        path: &Path,
        file: &Record,
        data: Payload,
        permit: &Permit,
    ) -> Result<()> {
        // The path is the framework's generated hexadecimal key. Neither a
        // user filename nor a signature appears in the URL.
        let url = format!("{}/{path}", self.bucket_url);
        let mut request = Request::builder()
            .method(Method::PUT)
            .uri(&url)
            .header(header::IF_NONE_MATCH, "*")
            .header(header::CONTENT_LENGTH, file.size)
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header("x-amz-meta-nuages-id", &file.id)
            .body(HttpRequestBody::empty())
            .map_err(|_| Error::Unavailable)?;
        let credentials = self
            .client
            .credentials()
            .get_credential()
            .await
            .map_err(|_| Error::Unavailable)?;
        AwsAuthorizer::new(&credentials, "s3", &self.region)
            .try_authorize(&mut request, Some(&file.digest))
            .map_err(|_| Error::Unavailable)?;
        let (mut parts, _) = request.into_parts();
        for header in ["authorization", "x-amz-security-token"] {
            if let Some(value) = parts.headers.get_mut(header) {
                value.set_sensitive(true);
            }
        }
        let body = Chunks::new(data, file.size as usize)
            .stream(permit.clone())
            .map_err(|_| std::io::Error::other("attachment read interrupted"));
        let response = self
            .upload
            .put(url)
            .headers(parts.headers)
            .body(reqwest::Body::wrap_stream(body))
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        match response.status() {
            StatusCode::PRECONDITION_FAILED | StatusCode::NOT_MODIFIED => Err(Error::Duplicate),
            status if status.is_success() => Ok(()),
            _ => Err(Error::Unavailable),
        }
    }
}
