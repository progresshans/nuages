//! A service-to-service delivery is authenticated on the exact received bytes.
//! The verifier and the local operator are selected when installing the route.
use super::{JsonInput, Output, Route};
use crate::{
    Command, Deadline, Error, Response, Result, auth::AccountKey, db::TxMode,
    service::CommandSource,
};
use axum::http::{HeaderName, Method};
use serde::de::DeserializeOwned;
use std::{collections::BTreeSet, pin::Pin, sync::Arc, time::Duration};

/// The provider's original request body and the singleton headers explicitly
/// declared on [Webhook]. No browser credentials or general request context.
pub struct WebhookRequest<'a> {
    headers: &'a [(&'static str, &'a str)],
    body: &'a [u8],
}

impl WebhookRequest<'_> {
    /// Look up a declared header case-insensitively. Missing, blank and
    /// duplicate values have already been rejected by the transport.
    pub fn header(&self, name: &str) -> Result<&str> {
        self.headers
            .iter()
            .find(|(key, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| *value)
            .ok_or(Error::Invalid("undeclared webhook header"))
    }

    /// Borrow the bounded body before any JSON parsing or normalization.
    pub fn body(&self) -> &[u8] {
        self.body
    }
}

/// An opt-in verification rule for a server-to-server JSON POST.
/// The configured operator is an existing account. The application checks
/// its current permissions and organization membership in the command.
pub struct Webhook {
    operator: AccountKey,
    pub(crate) headers: &'static [&'static str],
    verify: Box<dyn Fn(WebhookRequest<'_>) -> Result<()> + Send + Sync>,
    timeout: Option<Duration>,
}

impl Webhook {
    /// The first header carries the provider proof in OpenAPI. All listed
    /// headers must occur exactly once. Verify the provider's signature and
    /// freshness here. Return [Error::Forbidden] on failure. Keep verification
    /// synchronous, bounded and independent of database or network access.
    pub fn new(
        operator: impl Into<AccountKey>,
        headers: &'static [&'static str],
        verify: impl Fn(WebhookRequest<'_>) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            operator: operator.into(),
            headers,
            verify: Box::new(verify),
            timeout: None,
        }
    }

    /// Start a new budget on each verified delivery for actor lookup,
    /// command work and commit. Receiving the body uses [Route::read_timeout].
    #[must_use]
    pub fn command_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    fn validate(&self, name: &str) -> Result<()> {
        let mut names = BTreeSet::new();
        if self.headers.is_empty()
            || self.headers.iter().any(|key| {
                let lower = key.to_ascii_lowercase();
                HeaderName::from_bytes(key.as_bytes()).is_err()
                    || matches!(
                        lower.as_str(),
                        "cookie"
                            | "authorization"
                            | "origin"
                            | "x-csrf-token"
                            | "host"
                            | "content-type"
                            | "content-length"
                            | "content-encoding"
                            | "transfer-encoding"
                    )
                    || !names.insert(lower)
            })
        {
            return Err(Error::Schema(format!(
                "{name}: declare distinct webhook proof headers"
            )));
        }
        if self
            .timeout
            .is_some_and(|d| d.is_zero() || Deadline::after(d).is_err())
        {
            return Err(Error::Schema(format!(
                "{name}: invalid webhook command timeout"
            )));
        }
        Ok(())
    }

    pub(crate) fn verify(&self, headers: &[(&'static str, &str)], body: &[u8]) -> Result<()> {
        (self.verify)(WebhookRequest { headers, body })
    }
}

impl Route {
    /// Receive signed JSON at a fixed path. Requires [crate::App::commands].
    /// The verifier runs before the JSON schema or typed decoder. The handler
    /// borrows one authorized command. Return `Ok(())` after staging the
    /// receipt and durable work. The framework acknowledges with 204 only
    /// after commit, and rolls back a rejected handler. No automatic retries.
    ///
    /// Use `|cmd, event: Delivery| Box::pin(async move { ... })` to borrow
    /// the command across awaits. Store a provider-scoped event identifier
    /// in the same transaction to recognize redelivery after a lost response.
    pub fn webhook<T: DeserializeOwned + Send + 'static>(
        name: &str,
        path: &str,
        webhook: Webhook,
        input: impl Into<JsonInput>,
        handler: impl for<'a> Fn(
            &'a mut Command,
            T,
        ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        let operator = webhook.operator;
        let timeout = webhook.timeout;
        let handler = Arc::new(handler);
        let mut route = Self::view(
            name,
            path,
            Method::POST,
            Some(input.into()),
            Output::Empty,
            move |mut ctx| {
                let handler = handler.clone();
                async move {
                    let event = ctx.input::<T>()?;
                    let deadline = timeout.map(Deadline::after).transpose()?;
                    let mut cmd = ctx
                        .state
                        .command(
                            CommandSource::Local(operator),
                            ctx.id,
                            TxMode::Write,
                            deadline.as_ref(),
                        )
                        .await
                        .map_err(|error| match error {
                            // A missing or inactive service binding is not a
                            // challenge to authenticate with a browser session.
                            Error::LoginRequired => Error::Forbidden,
                            other => other,
                        })?;
                    // Command dereferences to a Transaction. Like Retry, do
                    // not commit if a callback substituted the transaction.
                    let token = cmd.connection_mut().transaction_token()?;
                    let work = handler(&mut cmd, event);
                    let result = match &deadline {
                        Some(limit) => limit.wait(work).await?,
                        None => work.await,
                    };
                    if !token.ptr_eq(&cmd.connection_mut().transaction_token()?) {
                        return Err(Error::Storage);
                    }
                    result?;
                    cmd.commit().await?;
                    Ok(Response::empty())
                }
            },
        );
        route.contract.webhook = Some(webhook);
        route
    }
}

impl<V> Route<V> {
    pub(super) fn validate_webhook(&self) -> Result<()> {
        let Some(hook) = &self.contract.webhook else {
            return Ok(());
        };
        let route = &self.contract;
        if route.public
            || route.api_token
            || route.additional_success().is_some()
            || route.rate_limit.is_some()
            || self.body != crate::web::BodyKind::Json
            || self.path.contains('{')
            || !route.query.is_empty()
            || !route.headers.is_empty()
            || route.paged
        {
            return Err(Error::Schema(format!(
                "{}: a webhook requires a fixed JSON POST without browser or API-token options",
                self.name
            )));
        }
        hook.validate(&self.name)
    }
}
