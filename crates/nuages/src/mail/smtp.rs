//! Lettre owns MIME serialization, SMTP framing, authentication and TLS.
//! Keep the connection and DATA stages separate: an interrupted submission
//! must never be reported as a safe retry just because a socket failed.

use std::time::Duration;

use lettre::{
    Message,
    message::{Attachment as MimeAttachment, Mailbox, MultiPart, SinglePart, header::ContentType},
    transport::smtp::{
        Error as SmtpError,
        authentication::{Credentials, DEFAULT_MECHANISMS},
        client::{AsyncSmtpConnection, TlsParameters},
        extension::ClientId,
        response::Severity,
    },
};
use tokio::time::{Instant, timeout_at};

use super::{Delivery, DeliveryError, Mail, Mailer, Transport, valid_address, valid_domain};
use crate::{Error, Result};

/// SMTP connection settings. The sender is configured separately on
/// [Mailer::smtp], not taken from untrusted message data.
pub struct Smtp {
    endpoint: Endpoint,
    port: u16,
    credentials: Option<(String, String)>,
}

enum Endpoint {
    Relay(String),
    StartTls(String),
    Local,
}

impl Smtp {
    /// TLS from the first byte, with certificate and host verification.
    pub fn relay(host: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::Relay(host.into()),
            port: 465,
            credentials: None,
        }
    }

    /// Require a successful STARTTLS upgrade before AUTH or MAIL.
    pub fn starttls(host: impl Into<String>) -> Self {
        Self {
            endpoint: Endpoint::StartTls(host.into()),
            port: 587,
            credentials: None,
        }
    }

    /// Development only. Plaintext to 127.0.0.1 with no authentication.
    pub fn local(port: u16) -> Self {
        Self {
            endpoint: Endpoint::Local,
            port,
            credentials: None,
        }
    }

    /// Override the port without changing the transport security policy.
    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    #[must_use]
    pub fn credentials(mut self, username: impl Into<String>, password: impl Into<String>) -> Self {
        self.credentials = Some((username.into(), password.into()));
        self
    }
}

enum Security {
    Implicit(TlsParameters),
    Upgrade(TlsParameters),
    Local,
}

pub(super) struct Relay {
    host: String,
    port: u16,
    security: Security,
    credentials: Option<Credentials>,
    from: Mailbox,
}

fn invalid() -> Error {
    Error::Schema("invalid SMTP configuration".into())
}

fn tls(host: &str) -> Result<TlsParameters> {
    if !valid_domain(host) {
        return Err(invalid());
    }
    TlsParameters::new(host.to_owned()).map_err(|_| invalid())
}

impl Mailer {
    /// Validate configuration without network I/O. Each send uses a fresh
    /// connection and one envelope recipient. No connection pool or retry.
    pub fn smtp(from: &str, config: Smtp) -> Result<Self> {
        if !valid_address(from) || config.port == 0 {
            return Err(invalid());
        }
        let from = Mailbox::new(None, from.parse().map_err(|_| invalid())?);
        let (security, host) = match config.endpoint {
            Endpoint::Relay(host) => (Security::Implicit(tls(&host)?), host),
            Endpoint::StartTls(host) => (Security::Upgrade(tls(&host)?), host),
            Endpoint::Local if config.credentials.is_none() => {
                (Security::Local, "127.0.0.1".into())
            }
            Endpoint::Local => return Err(invalid()),
        };
        let credentials = match config.credentials {
            None => None,
            Some((user, password))
                if !user.is_empty()
                    && !password.is_empty()
                    && !user.chars().any(char::is_control)
                    && !password.chars().any(char::is_control) =>
            {
                Some(Credentials::new(user, password))
            }
            Some(_) => return Err(invalid()),
        };
        Ok(Self::new(Transport::Smtp(Box::new(Relay {
            host,
            port: config.port,
            security,
            credentials,
            from,
        }))))
    }
}

impl Relay {
    pub(super) fn is_local(&self) -> bool {
        matches!(self.security, Security::Local)
    }

    fn message(&self, mail: Mail) -> std::result::Result<Message, DeliveryError> {
        let to = mail.to.parse().map_err(|_| DeliveryError::Permanent)?;
        let id = mail
            .id
            .map(|id| format!("<{id}@{}>", self.from.email.domain()));
        let builder = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(None, to))
            .subject(mail.subject)
            .message_id(id);

        let mut mixed = match (mail.html, mail.attachments.is_empty()) {
            (None, true) => {
                return builder
                    .singlepart(SinglePart::plain(mail.text))
                    .map_err(|_| DeliveryError::Permanent);
            }
            (Some(html), true) => {
                return builder
                    .multipart(MultiPart::alternative_plain_html(mail.text, html))
                    .map_err(|_| DeliveryError::Permanent);
            }
            (None, false) => MultiPart::mixed().singlepart(SinglePart::plain(mail.text)),
            (Some(html), false) => {
                MultiPart::mixed().multipart(MultiPart::alternative_plain_html(mail.text, html))
            }
        };
        for file in mail.attachments {
            let kind =
                ContentType::parse(&file.content_type).map_err(|_| DeliveryError::Permanent)?;
            mixed = mixed.singlepart(MimeAttachment::new(file.filename).body(file.bytes, kind));
        }
        builder
            .multipart(mixed)
            .map_err(|_| DeliveryError::Permanent)
    }

    async fn connect(&self) -> std::result::Result<AsyncSmtpConnection, SmtpError> {
        let hello = ClientId::default();
        let implicit = match &self.security {
            Security::Implicit(tls) => Some(tls.clone()),
            _ => None,
        };
        let mut connection = AsyncSmtpConnection::connect_tokio1(
            (self.host.as_str(), self.port),
            None,
            &hello,
            implicit,
            None,
        )
        .await?;
        if let Security::Upgrade(tls) = &self.security {
            connection.starttls(tls.clone(), &hello).await?;
        }
        if let Some(credentials) = &self.credentials {
            connection.auth(DEFAULT_MECHANISMS, credentials).await?;
        }
        Ok(connection)
    }

    pub(super) async fn send(
        &self,
        mail: Mail,
        timeout: Duration,
        deliveries: &super::Deliveries,
    ) -> Delivery {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(DeliveryError::Permanent)?;
        let message = self.message(mail)?;
        let wire = message.formatted();
        let mut connection = timeout_at(deadline, self.connect())
            .await
            .map_err(|_| deliveries.timeout(DeliveryError::Temporary))?
            .map_err(|error| {
                if error.is_permanent() || error.is_client() || error.is_tls() {
                    DeliveryError::Permanent
                } else {
                    DeliveryError::Temporary
                }
            })?;
        let response = timeout_at(deadline, connection.send(message.envelope(), &wire))
            .await
            .map_err(|_| deliveries.timeout(DeliveryError::Unknown))?
            .map_err(|error| {
                if error.is_transient() {
                    DeliveryError::Temporary
                } else if error.is_permanent() {
                    DeliveryError::Permanent
                } else {
                    DeliveryError::Unknown
                }
            })?;
        if response.code().severity != Severity::PositiveCompletion {
            return Err(DeliveryError::Unknown);
        }
        // A lost QUIT response cannot undo the server's final DATA acceptance.
        let _ = timeout_at(deadline, connection.quit()).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
