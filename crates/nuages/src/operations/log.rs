//! Operator diagnostics are deliberately separate from the transaction's
//! durable business and account audits.
use crate::{Error, Result};

/// Route names are declarations, not URLs. An application can still give a
/// route an arbitrary string. Do not reflect multiline or oversized labels.
pub(crate) fn label(name: &str) -> &str {
    if name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        name
    } else {
        "registered"
    }
}

pub(crate) fn outcome(status: u16) -> &'static str {
    match status {
        401 | 403 => "denied",
        400.. => "failed",
        _ => "ok",
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Failure(pub &'static str);

impl Failure {
    pub(crate) fn from_error(error: &Error) -> Self {
        Self(match error {
            // A public problem code may be application-defined. Field errors,
            // database messages and failed inputs are never log fields.
            Error::Conflict(_) => "conflict",
            Error::Storage => "storage",
            _ => error.code(),
        })
    }
}

/// A successful redirect can carry a mixture of committed and rejected
/// changes. Only counters travel to the response event, never the receipt.
#[derive(Clone, Default)]
pub(crate) struct Batch {
    pub denied: u64,
    pub failed: u64,
}
impl Batch {
    pub(crate) fn reject(&mut self, error: &Error) {
        if matches!(error.status(), 401 | 403) {
            self.denied += 1;
        } else {
            self.failed += 1;
        }
    }
}

pub(crate) fn account_change(operation_id: &str, action: &'static str) {
    tracing::info!(
        operation_id,
        action,
        outcome = "committed",
        "account change"
    );
}

pub(crate) fn mail_failure(error: crate::mail::DeliveryError) {
    use crate::mail::DeliveryError;
    let outcome = match error {
        DeliveryError::Temporary => "temporary",
        DeliveryError::Permanent => "permanent",
        DeliveryError::Unknown => "unknown",
    };
    tracing::warn!(outcome, "account mail delivery unconfirmed");
}

pub(crate) fn management_failure(error: &Error) {
    tracing::warn!(
        outcome = outcome(error.status()),
        code = Failure::from_error(error).0,
        "management command"
    );
}

// An HTTP command is covered by its one response event. Only a trusted
// local command needs its own outcome. Dropping it without a result is
// different from either an explicit rollback or a confirmed failed commit.
pub(crate) struct LocalCommand {
    pub id: String,
    open: bool,
}

impl LocalCommand {
    pub(crate) fn new() -> Self {
        Self {
            id: crate::web::request_id(),
            open: true,
        }
    }

    pub(crate) fn failed(&mut self, error: &Error) {
        if self.open {
            self.open = false;
            tracing::warn!(
                request_id = %self.id,
                outcome = outcome(error.status()),
                code = Failure::from_error(error).0,
                "local command"
            );
        }
    }

    pub(crate) fn finish(mut self, result: &Result<()>) {
        if let Err(error) = result {
            self.failed(error);
        }
        self.open = false;
    }
}
impl Drop for LocalCommand {
    fn drop(&mut self) {
        if self.open {
            tracing::warn!(request_id=%self.id, outcome="incomplete", "local command");
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests;
