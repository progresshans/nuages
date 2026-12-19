use std::io::{self, Cursor, Read, Seek, Write};

use image::{
    DynamicImage, ImageDecoder, ImageEncoder, ImageError, ImageFormat, Limits,
    codecs::{
        jpeg::{JpegDecoder, JpegEncoder},
        png::{PngDecoder, PngEncoder},
    },
};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use super::{Error, ImageOptions, Result};

pub(super) struct Variant {
    pub role: &'static str,
    pub mime: &'static str,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub hash: [u8; 32],
}

fn invalid() -> Error {
    Error::field("file", "invalid_image")
}

fn limit() -> Error {
    Error::field("file", "image_limit")
}

fn decode_error(err: ImageError) -> Error {
    match err {
        ImageError::Limits(_) => limit(),
        ImageError::Unsupported(_) => Error::UnsupportedMedia,
        _ => invalid(),
    }
}

pub(super) fn transform(mut file: NamedTempFile, opts: &ImageOptions) -> Result<[Variant; 2]> {
    // The caller may have just finished streaming to this exact handle.
    // Never re-open a client-supplied filename or use its MIME declaration.
    file.rewind().map_err(|_| Error::Unavailable)?;
    let mut bytes = Vec::new();
    file.as_file()
        .take(opts.max_upload_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Unavailable)?;
    if bytes.len() > opts.max_upload_bytes {
        return Err(Error::BodyLimit);
    }
    drop(file);
    let format = image::guess_format(&bytes).map_err(|_| Error::UnsupportedMedia)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(opts.max_width);
    limits.max_image_height = Some(opts.max_height);
    limits.max_alloc = Some(opts.max_decoded_bytes);
    let reader = Cursor::new(&bytes);
    // Some decoders can recover truncated streams. For uploads require an
    // actual end marker, in addition to a successful full pixel decode.
    let pixels = match format {
        ImageFormat::Png => {
            if !bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82") {
                return Err(invalid());
            }
            let png = PngDecoder::with_limits(reader, limits.clone()).map_err(decode_error)?;
            if png.is_apng().map_err(decode_error)? {
                return Err(Error::UnsupportedMedia);
            }
            decode(png, opts, limits)?
        }
        ImageFormat::Jpeg => {
            if !bytes.ends_with(&[0xff, 0xd9]) {
                return Err(invalid());
            }
            let jpeg = JpegDecoder::new(reader).map_err(decode_error)?;
            decode(jpeg, opts, limits)?
        }
        _ => return Err(Error::UnsupportedMedia),
    };
    drop(bytes);
    Ok([
        encode(&pixels, "display", opts.display_edge, format, opts)?,
        encode(&pixels, "thumb", opts.thumb_edge, format, opts)?,
    ])
}

fn decode(
    mut decoder: impl ImageDecoder,
    opts: &ImageOptions,
    limits: Limits,
) -> Result<DynamicImage> {
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    let size = pixels
        .checked_mul(decoder.color_type().bytes_per_pixel().into())
        .ok_or_else(limit)?;
    if pixels == 0 || pixels > opts.max_pixels || size > opts.max_decoded_bytes {
        return Err(limit());
    }
    decoder.set_limits(limits).map_err(decode_error)?;
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    Ok(image)
}

// Enforce the encoded size while the encoder is writing, not after it has
// already allocated an arbitrarily large output buffer.
struct Output {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > self.limit - self.bytes.len() {
            self.exceeded = true;
            return Err(io::Error::other("encoded image exceeds configured limit"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(
    pixels: &DynamicImage,
    role: &'static str,
    edge: u32,
    format: ImageFormat,
    opts: &ImageOptions,
) -> Result<Variant> {
    let scaled;
    let image = if pixels.width().max(pixels.height()) > edge {
        scaled = pixels.thumbnail(edge, edge);
        &scaled
    } else {
        pixels
    };
    let (width, height) = (image.width(), image.height());
    let mut output = Output {
        bytes: Vec::new(),
        limit: opts.max_output_bytes,
        exceeded: false,
    };
    // Fresh encoders receive pixels only. Do not copy source EXIF, comments,
    // original bytes, GPS information or other ancillary metadata.
    let (mime, result) = match format {
        ImageFormat::Jpeg => (
            "image/jpeg",
            JpegEncoder::new_with_quality(&mut output, opts.jpeg_quality).encode_image(image),
        ),
        ImageFormat::Png => (
            "image/png",
            PngEncoder::new(&mut output).write_image(
                image.as_bytes(),
                width,
                height,
                image.color().into(),
            ),
        ),
        _ => return Err(Error::UnsupportedMedia),
    };
    if output.exceeded {
        return Err(Error::field("file", "image_output_limit"));
    }
    result.map_err(|_| Error::Internal)?;
    let hash = Sha256::digest(&output.bytes).into();
    Ok(Variant {
        role,
        mime,
        width,
        height,
        bytes: output.bytes,
        hash,
    })
}
