//! Download a stream without collecting it or reading an application response
//! back into memory. All data and permissions must be selected before sending.
use super::Response;
use crate::{Error, Result};
use axum::{
    body::Body,
    http::{HeaderValue, header},
};
use futures_util::{Stream, StreamExt};
use std::{io, panic::AssertUnwindSafe};

pub(super) fn disposition(name: &str, extension: Option<&str>) -> Result<HeaderValue> {
    let invalid = || Error::Invalid("attachment name");
    let (stem, suffix) = name.rsplit_once('.').ok_or_else(invalid)?;
    if stem.is_empty()
        || suffix.is_empty()
        || name.len() > 255
        || !stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        || !suffix.bytes().all(|c| c.is_ascii_alphanumeric())
        || extension.is_some_and(|required| suffix != required)
    {
        return Err(invalid());
    }
    HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")).map_err(|_| invalid())
}

impl Response {
    /// Download a binary file on a Route::download or an authorized admin page.
    /// The source is polled on demand. A late error ends the body and never
    /// re-executes the handler. Do not put writes in the stream.
    pub fn stream_attachment(
        name: &str,
        chunks: impl Stream<Item = Result<Vec<u8>>> + Send + 'static,
    ) -> Result<Self> {
        Self::attachment(disposition(name, None)?, "application/octet-stream", chunks)
    }

    pub(crate) fn attachment(
        filename: HeaderValue,
        mime: &'static str,
        chunks: impl Stream<Item = Result<Vec<u8>>> + Send + 'static,
    ) -> Result<Self> {
        // Body errors arrive after dispatch. Never pass storage details or a
        // panic payload to the transport, and never convert a failure to EOF.
        let chunks = AssertUnwindSafe(chunks)
            .catch_unwind()
            .map(|chunk| match chunk {
                Ok(Ok(bytes)) => Ok(bytes),
                _ => Err(io::Error::other("attachment stream interrupted")),
            });
        let mut response = Self::bytes(Body::from_stream(chunks), mime);
        response
            .0
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, filename);
        Ok(response)
    }

    /// Write a fixed-width UTF-8 CSV one row at a time. The CSV encoder
    /// preserves cell values, including newlines. Treat untrusted text as
    /// data before passing it to a spreadsheet program.
    #[cfg(feature = "csv")]
    pub fn csv_attachment<const N: usize, Rows, Cell>(
        name: &str,
        columns: [&str; N],
        rows: Rows,
    ) -> Result<Self>
    where
        Rows: IntoIterator<Item = [Cell; N]>,
        Rows::IntoIter: Send + 'static,
        Cell: AsRef<str> + 'static,
    {
        if N == 0 {
            return Err(Error::Invalid("empty CSV columns"));
        }
        let disposition = disposition(name, Some("csv"))?;
        let first = csv_row(columns)?;
        let chunks = std::iter::once(Ok(first)).chain(rows.into_iter().map(csv_row));
        Self::attachment(
            disposition,
            "text/csv; charset=utf-8",
            futures_util::stream::iter(chunks),
        )
    }
}

#[cfg(feature = "csv")]
fn csv_row<T: AsRef<str>, const N: usize>(row: [T; N]) -> Result<Vec<u8>> {
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .quote_style(csv::QuoteStyle::Always)
        .from_writer(Vec::new());
    writer
        .write_record(row.iter().map(|cell| cell.as_ref()))
        .map_err(|_| Error::Internal)?;
    writer.into_inner().map_err(|_| Error::Internal)
}
