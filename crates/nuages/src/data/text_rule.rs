//! A model text codec is local to the running app, unlike the physical
//! constraints retained in migration history.
use super::{Error, FieldError, Result, Row, Scalar, Store};

type Check<T> = std::result::Result<T, &'static str>;

/// Reusable wire formats for text-backed values. Formats do not change
/// physical columns, collations or the spelling of an existing record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    Email,
    Slug,
    UnicodeSlug,
    FilePath,
    Uuid,
    IpAddr,
    /// Absolute HTTP(S) link with a host and no embedded credentials.
    Url,
    Choices(&'static [(&'static str, &'static str)]),
}

// Check before optional trimming as well as after custom normalization.
// Rust's is_control doesn't cover zero-width and bidi formatting marks.
fn url_control(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' |
            '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
        )
}

// The URL parser normally repairs malformed web links (such as a single
// slash) and removes empty credentials. Reject syntax violations instead
// of silently interpreting them. Never replace the original spelling.
fn web_url(value: &str) -> bool {
    let Some((_, rest)) = value.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || authority.ends_with(':')
        || value.chars().any(|c| c.is_whitespace() || url_control(c))
    {
        return false;
    }
    let violation = std::cell::Cell::new(false);
    let parsed = url::Url::options()
        .syntax_violation_callback(Some(&|_| violation.set(true)))
        .parse(value);
    let Ok(parsed) = parsed else { return false };
    !violation.get()
        && matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some_and(|host| {
            let host = host.strip_suffix('.').unwrap_or(host);
            !host.split('.').any(str::is_empty)
        })
}

impl TextFormat {
    fn check(self, value: &str) -> Check<()> {
        match self {
            Self::Email if !crate::mail::valid_address(value) => Err("invalid_email"),
            Self::Uuid if value.parse::<super::Uuid>().is_err() => Err("invalid_value"),
            Self::IpAddr
                if !value
                    .parse::<super::IpAddr>()
                    .is_ok_and(|ip| ip.to_string() == value) =>
            {
                Err("invalid_value")
            }
            Self::UnicodeSlug
                if value.is_empty()
                    || !value
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '-' || c == '_') =>
            {
                Err("invalid_value")
            }
            Self::FilePath if !super::file_path::valid(value) => Err("invalid_value"),
            Self::Slug if !crate::input::valid_slug(value) => Err("invalid_value"),
            Self::Url if !web_url(value) => Err("invalid_url"),
            Self::Choices(entries) if !entries.iter().any(|(key, _)| *key == value) => {
                Err("invalid_value")
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy)]
pub struct TextRule {
    pub format: Option<TextFormat>,
    pub(crate) raw_max_len: Option<usize>,
    pub(crate) canonical_input_max_len: Option<usize>,
    pub(crate) trim: bool,
    pub(crate) normalize: Option<fn(&str) -> String>,
    pub(crate) validate: Option<fn(&str) -> Check<()>>,
}

impl TextRule {
    pub const fn new(
        raw_max_len: Option<usize>,
        trim: bool,
        normalize: Option<fn(&str) -> String>,
        validate: Option<fn(&str) -> Check<()>>,
    ) -> Self {
        Self {
            format: None,
            raw_max_len,
            canonical_input_max_len: None,
            trim,
            normalize,
            validate,
        }
    }

    pub const fn with_format(mut self, format: TextFormat) -> Self {
        self.format = Some(format);
        self
    }

    // A longer wire spelling is valid only if it already represents an
    // unchanged canonical value. Plain raw_max_len keeps its strict meaning.
    pub const fn with_canonical_input(mut self, limit: usize) -> Self {
        self.canonical_input_max_len = Some(limit);
        self
    }

    fn stable(self, text: &str) -> bool {
        (!self.trim || text.trim() == text) && self.normalize.is_none_or(|f| f(text) == text)
    }

    fn raw(self, text: &str) -> Check<()> {
        if self.format == Some(TextFormat::Url) && text.chars().any(url_control) {
            return Err("invalid_url");
        }
        if text.contains('\0') {
            return Err("invalid_value");
        }
        if let Some(raw) = self.raw_max_len {
            let len = text.chars().count();
            // Bound work before calling a user-supplied normalizer.
            if len > raw
                && !(self.canonical_input_max_len.is_some_and(|max| len <= max)
                    && self.stable(text))
            {
                return Err("raw_too_long");
            }
        }
        Ok(())
    }

    pub(crate) fn check_raw(self, name: &str, text: &str) -> std::result::Result<(), FieldError> {
        self.raw(text).map_err(|code| {
            let err = FieldError::new(name, code);
            if code == "raw_too_long" {
                err.with_params(serde_json::json!({"max":self.raw_max_len}))
            } else {
                err
            }
        })
    }

    pub(crate) fn normalized(self, text: &str) -> Option<String> {
        self.normalize.map(|normalize| normalize(text))
    }

    pub(crate) fn canonical(self, text: &str) -> Check<()> {
        if text.contains('\0') {
            return Err("invalid_value");
        }
        if let Some(format) = self.format {
            format.check(text)?;
        }
        if let Some(validate) = self.validate {
            validate(text)?;
        }
        Ok(())
    }

    /// Reading is not a data migration. In particular a previously distinct
    /// unique key must never be silently replaced with another spelling.
    pub(crate) fn accepts_stored(self, text: &str) -> bool {
        self.stable(text) && self.canonical(text).is_ok()
    }

    pub fn read(self, row: &Row, column: &str) -> Result<String> {
        let text = String::read(row, column)?;
        if self.accepts_stored(&text) {
            Ok(text)
        } else {
            Err(Error::Storage)
        }
    }

    pub(crate) fn prepare(self, mut text: String) -> Check<String> {
        self.raw(&text)?;
        let trimmed = if self.trim { text.trim() } else { &text };
        if let Some(normalized) = self.normalized(trimmed) {
            text = normalized;
        } else if trimmed.len() != text.len() {
            text = trimmed.to_owned();
        }
        self.canonical(&text)?;
        Ok(text)
    }

    pub fn scalar(self, text: String) -> Scalar {
        match self.prepare(text) {
            Ok(text) => Scalar::Text(text),
            Err(code) => Scalar::Rejected(code),
        }
    }
}
