//! Single-recipient mail, with local capture and opt-in external delivery.
//!
//! Authorize the recipient and load permitted attachments **before** calling
//! [Mailer::send]. The provider gets the entire message. No type containing
//! message data or credentials implements Debug or Serialize.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

use crate::{Error, Result};
use futures_util::future::BoxFuture;

#[cfg(feature = "smtp")]
mod smtp;
#[cfg(feature = "smtp")]
pub use smtp::Smtp;

/// A provider's result for one submission. Never includes server replies,
/// credentials, recipient addresses or message bodies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeliveryError {
    /// The provider did not accept the message. A new attempt may succeed.
    #[error("mail temporarily rejected")]
    Temporary,
    /// Correct the message or configuration before another attempt.
    #[error("mail rejected")]
    Permanent,
    /// The provider may have accepted it. Reconcile before any retry.
    #[error("mail acceptance unknown")]
    Unknown,
}

/// One complete message. A single recipient makes partial acceptance
/// impossible and prevents leaking another recipient's address.
pub struct Mail {
    to: String,
    subject: String,
    text: String,
    html: Option<String>,
    attachments: Vec<Attachment>,
    id: Option<String>,
}

impl Mail {
    /// Use a bare ASCII mailbox and a single-line subject. No display names
    /// or raw headers. The plain text is also the fallback for HTML readers.
    pub fn new(
        to: impl Into<String>,
        subject: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<Self> {
        let to = to.into();
        let subject = subject.into();
        let text = text.into();
        if !valid_address(&to) {
            return Err(Error::field("to", "invalid_email"));
        }
        if !single_line(&subject) || text.trim().is_empty() {
            return Err(Error::Invalid("mail requires a subject and text"));
        }
        Ok(Self {
            to,
            subject,
            text,
            html: None,
            attachments: Vec::new(),
            id: None,
        })
    }

    /// Add an alternative rendering. Escape untrusted values in your template.
    #[must_use]
    pub fn html(mut self, html: impl Into<String>) -> Self {
        self.html = Some(html.into());
        self
    }

    #[must_use]
    pub fn attach(mut self, attachment: Attachment) -> Self {
        self.attachments.push(attachment);
        self
    }

    /// An opaque, non-secret event identifier, unique within the sending
    /// domain. SMTP uses it as the local part of Message-ID. This aids
    /// reconciliation and does not promise provider-side deduplication.
    pub fn delivery_id(mut self, id: impl Into<String>) -> Result<Self> {
        let id = id.into();
        if id.len() > 64
            || id.split('.').any(|part| {
                part.is_empty()
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            })
        {
            return Err(Error::Invalid("invalid mail delivery identifier"));
        }
        self.id = Some(id);
        Ok(self)
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn to(&self) -> &str {
        &self.to
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn html_body(&self) -> Option<&str> {
        self.html.as_deref()
    }

    pub fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }
}

/// An authorized snapshot. Providers do not read arbitrary file paths.
pub struct Attachment {
    filename: String,
    content_type: String,
    bytes: Vec<u8>,
}

impl Attachment {
    /// Supply a single file name and a concrete media type, without parameters.
    pub fn new(
        filename: impl Into<String>,
        content_type: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<Self> {
        let filename = filename.into();
        let content_type = content_type.into();
        if !single_line(&filename)
            || matches!(filename.trim(), "." | "..")
            || filename.contains(['/', '\\', ':', '"'])
        {
            return Err(Error::Invalid("invalid attachment name"));
        }
        // RFC 6838 restricted-name for both components. No wildcards or
        // user-supplied MIME parameters such as boundary or filename.
        fn valid_name(s: &str) -> bool {
            s.len() <= 127
                && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b))
        }
        if !content_type.split_once('/').is_some_and(|(kind, subtype)| {
            valid_name(kind) && valid_name(subtype) && !kind.eq_ignore_ascii_case("multipart")
        }) {
            return Err(Error::Invalid("invalid attachment content type"));
        }
        Ok(Self {
            filename,
            content_type,
            bytes: bytes.into(),
        })
    }

    pub fn filename(&self) -> &str {
        &self.filename
    }

    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

pub(crate) fn single_line(s: &str) -> bool {
    !s.trim().is_empty()
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// ASCII dot-atom and DNS-style domain. Account lookup additionally folds
/// case, but the transport preserves the address supplied by the app.
pub(crate) fn valid_address(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    value.len() <= 254
        && local.len() <= 64
        && local.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_\x60{|}~".contains(&b))
        })
        && domain.contains('.')
        && valid_domain(domain)
}

fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

type Delivery = std::result::Result<(), DeliveryError>;
type Provider = dyn Fn(Mail) -> BoxFuture<'static, Delivery> + Send + Sync;

enum Transport {
    Local(Mutex<VecDeque<Mail>>),
    Provider(Box<Provider>),
    #[cfg(feature = "smtp")]
    Smtp(Box<smtp::Relay>),
}

/// Counters scoped to a mailer and its clones. They never contain a message,
/// recipient or server reply. A dropped send can also mean ambiguous delivery.
#[derive(Clone, Copy, Debug, serde::Serialize)]
#[non_exhaustive]
pub struct DeliverySnapshot {
    pub activity: crate::ActivitySnapshot,
    pub accepted: u64,
    pub temporary: u64,
    pub permanent: u64,
    pub unknown: u64,
    /// Subset of temporary and unknown results from the transport deadline.
    /// A caller dropping the future instead increments `activity.cancelled`.
    pub timeouts: u64,
}

#[derive(Default)]
struct Deliveries {
    activity: crate::operations::Activity,
    accepted: AtomicU64,
    temporary: AtomicU64,
    permanent: AtomicU64,
    unknown: AtomicU64,
    timeouts: AtomicU64,
}

impl Deliveries {
    fn timeout(&self, outcome: DeliveryError) -> DeliveryError {
        self.timeouts.fetch_add(1, Relaxed);
        outcome
    }
}

/// A clone shares the transport, delivery counters and local inbox.
#[derive(Clone)]
pub struct Mailer {
    transport: Arc<Transport>,
    deliveries: Arc<Deliveries>,
    timeout: Duration,
}

impl Mailer {
    fn new(transport: Transport) -> Self {
        Self {
            transport: Arc::new(transport),
            deliveries: Default::default(),
            timeout: Duration::from_secs(60),
        }
    }

    /// An isolated in-memory inbox for development and tests.
    pub fn local() -> Self {
        Self::new(Transport::Local(Default::default()))
    }

    /// Supply an application-owned transport. Return success only on
    /// confirmed acceptance and [DeliveryError::Unknown] on ambiguous I/O.
    /// Do not log, retain or resubmit account links.
    pub fn provider<F, Fut>(send: F) -> Self
    where
        F: Fn(Mail) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::result::Result<(), DeliveryError>> + Send + 'static,
    {
        Self::new(Transport::Provider(Box::new(move |mail| {
            Box::pin(send(mail))
        })))
    }

    /// Bound each external attempt, including setup. The default is 60 seconds.
    pub fn timeout(mut self, timeout: Duration) -> Result<Self> {
        if timeout.is_zero() || std::time::Instant::now().checked_add(timeout).is_none() {
            return Err(Error::Invalid("invalid mail delivery timeout"));
        }
        self.timeout = timeout;
        Ok(self)
    }

    pub(crate) fn delivery_window(&self) -> Duration {
        self.timeout
    }

    pub(crate) fn is_local(&self) -> bool {
        matches!(self.transport.as_ref(), Transport::Local(_))
    }

    pub(crate) fn requires_https(&self) -> bool {
        match self.transport.as_ref() {
            Transport::Local(_) => false,
            Transport::Provider(_) => true,
            #[cfg(feature = "smtp")]
            Transport::Smtp(relay) => !relay.is_local(),
        }
    }

    /// Sample cumulative outcomes without contacting the provider.
    pub fn snapshot(&self) -> DeliverySnapshot {
        let c = &self.deliveries;
        DeliverySnapshot {
            activity: c.activity.snapshot(),
            accepted: c.accepted.load(Relaxed),
            temporary: c.temporary.load(Relaxed),
            permanent: c.permanent.load(Relaxed),
            unknown: c.unknown.load(Relaxed),
            timeouts: c.timeouts.load(Relaxed),
        }
    }

    /// Submit once. Success means the next hop accepted the message. Dropping
    /// this future while it is in progress may leave acceptance unknown.
    pub async fn send(&self, mail: Mail) -> std::result::Result<(), DeliveryError> {
        let c = &self.deliveries;
        let result = c.activity.start().finish(self.submit(mail).await);
        let counter = match result {
            Ok(()) => &c.accepted,
            Err(DeliveryError::Temporary) => &c.temporary,
            Err(DeliveryError::Permanent) => &c.permanent,
            Err(DeliveryError::Unknown) => &c.unknown,
        };
        counter.fetch_add(1, Relaxed);
        result
    }

    async fn submit(&self, mail: Mail) -> Delivery {
        match self.transport.as_ref() {
            Transport::Local(inbox) => {
                inbox
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .push_back(mail);
                Ok(())
            }
            Transport::Provider(send) => tokio::time::timeout(self.timeout, send(mail))
                .await
                .unwrap_or_else(|_| Err(self.deliveries.timeout(DeliveryError::Unknown))),
            #[cfg(feature = "smtp")]
            Transport::Smtp(relay) => relay.send(mail, self.timeout, &self.deliveries).await,
        }
    }

    /// Consume the oldest local message. External transports retain no copy.
    pub fn take(&self) -> Option<Mail> {
        let Transport::Local(inbox) = self.transport.as_ref() else {
            return None;
        };
        inbox
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .pop_front()
    }
}

#[cfg(test)]
mod tests;
