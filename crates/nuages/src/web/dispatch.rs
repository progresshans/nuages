use std::{collections::BTreeMap, error::Error as _, sync::Arc};

use axum::{
    body::to_bytes,
    extract::{FromRequestParts, Path, Request},
    http::{HeaderMap, HeaderValue, Method, header},
    response::Response as HttpResponse,
};
use http_body_util::LengthLimitError;
use rand::{RngCore, rngs::OsRng};
use tokio::time::timeout;

use super::{
    BodyKind, Context, Credential, Endpoint, Format, Response,
    cors::Preflight,
    middleware::{Chain, RequestHeaders, guarded},
    rate::Limiter,
    response::problem,
};
use crate::{Error, Result, app::Runtime, auth, input, operations::log};

pub(super) fn single<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>> {
    let mut values = headers.get_all(name).iter();
    let value = values
        .next()
        .map(|v| v.to_str())
        .transpose()
        .map_err(|_| Error::Invalid("header"))?;
    if values.next().is_some() {
        return Err(Error::Invalid("duplicate header"));
    }
    Ok(value)
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>> {
    let mut token = None;
    for value in headers.get_all(header::COOKIE) {
        for pair in value
            .to_str()
            .map_err(|_| Error::Invalid("cookie"))?
            .split(';')
        {
            if let Some((k, v)) = pair.trim().split_once('=')
                && k == name
                && token.replace(v).is_some()
            {
                return Err(Error::Invalid("duplicate cookie"));
            }
        }
    }
    Ok(token)
}

fn check_host(req: &Request, state: &Runtime) -> Result<()> {
    let host = single(req.headers(), "host")?.or_else(|| req.uri().authority().map(|a| a.as_str()));
    if host.is_none_or(|h| !h.eq_ignore_ascii_case(&state.host))
        || req
            .uri()
            .authority()
            .is_some_and(|a| !a.as_str().eq_ignore_ascii_case(&state.host))
    {
        return Err(Error::Invalid("untrusted host"));
    }
    Ok(())
}

pub(crate) fn request_id() -> String {
    let mut id = [0; 16];
    OsRng.fill_bytes(&mut id);
    hex::encode(id)
}

fn log_response(response: &HttpResponse, id: &str, route: &str, status: u16, elapsed_us: u64) {
    let extensions = response.extensions();
    let failures = extensions.get::<log::Batch>();
    let outcome = if failures.is_some() {
        "batch_errors"
    } else {
        log::outcome(status)
    };
    let route = log::label(route);
    let code = extensions.get::<log::Failure>().map(|failure| failure.0);
    tracing::info!(
        request_id = %id,
        route = %route,
        status,
        elapsed_us,
        outcome,
        code,
        denied_items = failures.map(|batch| batch.denied),
        failed_items = failures.map(|batch| batch.failed),
        "response"
    );
}

fn finish(mut response: Response, id: &str, language: &'static str) -> HttpResponse {
    let versioned = response.0.status().is_success()
        && response
            .0
            .extensions()
            .get::<super::VersionedAsset>()
            .is_some()
        && !response.0.headers().contains_key(header::SET_COOKIE);
    let h = response.0.headers_mut();
    if let Ok(value) = HeaderValue::from_str(id) {
        h.insert("x-request-id", value);
    }
    if versioned {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    } else {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        h.insert(header::CONTENT_LANGUAGE, HeaderValue::from_static(language));
    }
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    // Native form POSTs need an Origin. Do not transmit path/query values
    // (including reset links), or null the Origin with no-referrer.
    h.insert("referrer-policy", HeaderValue::from_static("strict-origin"));
    h.insert("content-security-policy",HeaderValue::from_static("default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'"));
    response.0
}

// Keep the chain outside the cancellable operation. A shutdown can replace
// the work with an error response, while a dropped client future has no
// response to finish. Interrupted work retains its own metrics classification.
struct Outcome<'a> {
    response: Response,
    language: &'static str,
    observation: Option<crate::operations::Observation<'a>>,
}

impl Outcome<'_> {
    fn stopped(id: &str, safe: bool, admitted: bool) -> Self {
        // Even a POST cannot have committed before its first application
        // hook. Retain the conservative outcome once admission succeeded.
        let error = if !admitted {
            Error::Unavailable
        } else if safe {
            Error::Cancelled
        } else {
            Error::CommitUnknown
        };
        tracing::warn!(request_id = %id, code = error.code(), "request stopped during shutdown");
        Self {
            response: problem(&error, id, true, None),
            language: "ko",
            observation: None,
        }
    }

    fn complete(self, chain: Chain<'_>, id: &str, route: &str) -> HttpResponse {
        let mut response = finish(self.response, id, self.language);
        chain.finish(&mut response, self.language);
        if let Some(observation) = self.observation {
            let status = response.status().as_u16();
            let elapsed_us = observation.finish(status);
            log_response(&response, id, route, status, elapsed_us);
        }
        response
    }
}

// Stop requests that arrive on still-open connections after draining
// starts. Admitted handlers may use the whole grace period. A dropped
// write may have committed even if we can still send a response.
async fn during_shutdown<'a>(
    state: &Runtime,
    work: std::pin::Pin<&mut impl Future<Output = Outcome<'a>>>,
) -> Option<Outcome<'a>> {
    if state.metrics.draining() {
        return None;
    }
    let work = state.admission.scope(work);
    if let Some(abort) = &state.abort_http {
        let mut cancelled = abort.subscribe();
        tokio::select! {
            biased;
            _ = cancelled.wait_for(|v| *v) => None,
            response = work => Some(response),
        }
    } else {
        Some(work.await)
    }
}

pub(super) async fn other(
    state: Arc<Runtime>,
    req: Request,
    allow: Option<Arc<str>>,
    options: Option<Preflight>,
) -> HttpResponse {
    let id = request_id();
    let safe = req.method().is_safe();
    let mut chain = Chain::new(&state.middleware, req.method(), None, &id);
    let outcome = {
        let work = std::pin::pin!(other_active(&state, req, allow, options, &id, &mut chain));
        during_shutdown(&state, work).await
    };
    outcome
        .unwrap_or_else(|| Outcome::stopped(&id, safe, chain.admitted()))
        .complete(chain, &id, "fallback")
}

async fn other_active<'a>(
    state: &'a Arc<Runtime>,
    req: Request,
    allow: Option<Arc<str>>,
    options: Option<Preflight>,
    id: &str,
    chain: &mut Chain<'a>,
) -> Outcome<'a> {
    let observation = state.metrics.start();
    let host = check_host(&req, state);
    let method = req.method().clone();
    let admitted = async {
        // The streaming body remains with the outer future. Only the
        // checked host result and HTTP method are needed across this wait.
        host?;
        let slot = state.admission.enter(&method, None, &state.metrics).await?;
        chain.enter(slot, &RequestHeaders::default()).await
    }
    .await;
    let mut res = if let Err(e) = admitted {
        problem(&e, id, true, None)
    } else if let Some(operations) = &options {
        state
            .cors
            .options(operations, req.headers())
            .unwrap_or_else(|e| problem(&e, id, true, None))
    } else {
        problem(
            &if allow.is_some() {
                Error::Method
            } else {
                Error::NotFound
            },
            id,
            true,
            None,
        )
    };
    if options.as_ref().is_some_and(|routes| !routes.is_empty()) {
        res.0.headers_mut().append(
            header::VARY,
            HeaderValue::from_static(
                "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
            ),
        );
    }
    let status = res.0.status().as_u16();
    if matches!(status, 204 | 405)
        && let Some(allow) = allow
        && let Ok(value) = HeaderValue::from_str(&allow)
    {
        res.0.headers_mut().insert(header::ALLOW, value);
    }
    Outcome {
        response: res,
        language: "ko",
        observation: Some(observation),
    }
}

pub(super) async fn handle(
    state: Arc<Runtime>,
    ep: Arc<Endpoint>,
    limiter: Option<Arc<Limiter>>,
    req: Request,
) -> HttpResponse {
    let id = request_id();
    let safe = req.method().is_safe();
    let mut chain = Chain::new(&state.middleware, req.method(), Some(&ep), &id);
    let outcome = {
        let work = std::pin::pin!(handle_active(&state, &ep, limiter, req, &id, &mut chain));
        during_shutdown(&state, work).await
    };
    outcome
        .unwrap_or_else(|| Outcome::stopped(&id, safe, chain.admitted()))
        .complete(chain, &id, &ep.name)
}

async fn handle_active<'a>(
    state: &'a Arc<Runtime>,
    ep: &Arc<Endpoint>,
    limiter: Option<Arc<Limiter>>,
    req: Request,
    id: &str,
    chain: &mut Chain<'a>,
) -> Outcome<'a> {
    let observation = state.metrics.start();
    let mut language = "ko";
    let method = req.method().clone();
    let failure = |e: &Error, language: &'static str| {
        let lang = korean(language);
        // Keep even malformed form submissions in the HTML flow. No submitted
        // body, cookie or request-derived location is passed to this template.
        let context = (ep.format == Format::Html).then(|| Context {
            endpoint: ep.clone(),
            method: method.clone(),
            state: state.clone(),
            params: BTreeMap::new(),
            credential: None,
            query: input::Fields::new(),
            data: input::Fields::new(),
            guest_submission: None,
            path: "/".into(),
            id: id.to_owned(),
            data_scope: Default::default(),
            headers: RequestHeaders::default(),
            form: true,
            read_only: true,
            ko: lang,
            language,
            #[cfg(feature = "images")]
            upload: None,
            #[cfg(feature = "files")]
            files: None,
        });
        super::response::localized_problem(
            e,
            id,
            lang,
            context.as_ref(),
            #[cfg(feature = "i18n")]
            Some(state.locales.selected(language)),
            #[cfg(feature = "i18n")]
            ep.translation_scope.as_deref(),
        )
    };
    let mut grant = None;
    let prepared = async {
        check_host(&req, state)?;
        // Resolve a grant even for a guard error, but report origin errors
        // through the ordinary language and credential validation path.
        let origin = if ep.api_token() || ep.webhook().is_some() {
            // These endpoints are exclusively for non-browser clients.
            // A webhook cannot fall back to a bearer token either.
            let headers = req.headers();
            if headers.contains_key(header::ORIGIN)
                || headers.contains_key(header::COOKIE)
                || headers.contains_key("x-csrf-token")
                || (ep.webhook().is_some() && headers.contains_key(header::AUTHORIZATION))
            {
                Err(Error::Forbidden)
            } else {
                Ok(())
            }
        } else {
            state
                .cors
                .check(&state.origin, &ep.name, req.method(), req.headers())
                .map(|value| grant = value)
        };
        let condition = ep
            .service()
            .filter(|c| c.conditional)
            .map(|_| super::conditional::Condition::capture(req.headers()));
        let headers = RequestHeaders::capture(ep, req.headers())?;
        let slot = state
            .admission
            .enter(&method, Some(ep.write_action()), &state.metrics)
            .await?;
        chain.enter(slot, &headers).await?;
        let mut prepared = prepare(state, ep, req, id, &mut language, origin).await?;
        prepared.0.headers = headers;
        if let Some(limiter) = limiter {
            limiter.admit(&prepared.0)?;
        }
        Ok::<_, Error>((prepared, condition))
    }
    .await;
    let mut result = match prepared {
        Ok(((mut ctx, fresh, lang), condition)) => {
            ctx.data_scope = chain.data();
            let form = ctx.form;
            let mut response = match guarded(async {
                // A form can call an application validator. Run it after
                // admission and inside the same error boundary as the view.
                if let Some(contract) = ep.service() {
                    contract.bind_input(&mut ctx)?;
                }
                let frame = crate::data::current::Frame::request(&ctx);
                let response = frame.bind(async { (ep.handler)(ctx).await }).await?;
                if let Some(contract) = ep.service() {
                    contract.check_response(&response)?;
                }
                if let Some(condition) = condition {
                    return condition.apply(response).await;
                }
                Ok(response)
            })
            .await
            {
                Ok(res) => res,
                Err(e) => failure(&e, language),
            };
            if let Some(new) = fresh
                && !response.0.headers().contains_key(header::SET_COOKIE)
                && let Ok(value) = HeaderValue::from_str(&new)
            {
                response.0.headers_mut().append(header::SET_COOKIE, value);
            }
            if lang && form {
                let flag = if state.secure { "; Secure" } else { "" };
                let value = format!(
                    "nuages_lang={}; Path=/; HttpOnly; SameSite=Lax{flag}",
                    language
                );
                if let Ok(value) = HeaderValue::from_str(&value) {
                    response.0.headers_mut().append(header::SET_COOKIE, value);
                }
            }
            response
        }
        Err(error) => failure(&error, language),
    };
    if let Some(contract) = ep.service() {
        contract.lifecycle.apply(result.0.headers_mut());
    }
    if ep.api_token() && result.0.status().as_u16() == 401 {
        result.0.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"Nuages\""),
        );
    }
    state.cors.finish(ep, grant, result.0.headers_mut());
    Outcome {
        response: result,
        language,
        observation: Some(observation),
    }
}

// Axum decodes route captures. Reject malformed escapes before extraction
// so a literal '%' and a valid escape cannot denote the same segment.
fn valid_escapes(path: &str) -> bool {
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%'
            && !(bytes.next().is_some_and(|c| c.is_ascii_hexdigit())
                && bytes.next().is_some_and(|c| c.is_ascii_hexdigit()))
        {
            return false;
        }
    }
    true
}

async fn prepare(
    state: &Arc<Runtime>,
    ep: &Arc<Endpoint>,
    req: Request,
    id: &str,
    language: &mut &'static str,
    origin: Result<()>,
) -> Result<(Context, Option<String>, bool)> {
    let service = ep.service();
    if ep.webhook().is_some() && req.uri().query().is_some() {
        return Err(Error::Invalid("unexpected webhook query"));
    }
    let mut query = input::encoded_with(req.uri().query().unwrap_or("").as_bytes(), |name| {
        service.is_some_and(|c| c.repeated(name))
    })?;
    let lang = query.remove("lang");
    let registered = |name: &str| state.catalog.language(name);
    let cookie_lang = cookie(req.headers(), "nuages_lang")?;
    *language = if let Some(value) = &lang {
        value
            .as_str()
            .and_then(registered)
            .ok_or(Error::Invalid("language"))?
    } else {
        cookie_lang
            .and_then(registered)
            .or_else(|| {
                req.headers()
                    .get(header::ACCEPT_LANGUAGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|value| preferred(value, registered))
            })
            .unwrap_or("ko")
    };
    let mutation = !matches!(*req.method(), Method::GET | Method::HEAD);
    let form = ep.format == Format::Html;
    origin?;
    let mut fresh = None;
    let credential = if ep.webhook().is_some() {
        // Verification takes place on the original bytes in read(). No
        // browser principal or session is loaded for this operation.
        None
    } else if ep.api_token() {
        let auth = state.auth.as_ref().ok_or(Error::LoginRequired)?;
        let (_, secret) = single(req.headers(), "authorization")?
            .and_then(|header| header.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
            .ok_or(Error::LoginRequired)?;
        Some(Credential::Token(
            auth.authenticate_token(&ep.name, secret).await?,
        ))
    } else if let Some(auth) = &state.auth
        && ep.format != Format::Static
    {
        if (auth.config().api_tokens_enabled() || service.is_some_and(|c| c.guest.is_some()))
            && req.headers().contains_key(header::AUTHORIZATION)
        {
            return Err(Error::Forbidden);
        }
        let raw_cookie = cookie(req.headers(), auth::cookie_name(state.secure))?;
        let session = if mutation {
            let session = auth
                .existing_session(raw_cookie.ok_or(Error::Csrf)?)
                .await?
                .ok_or(Error::Csrf)?;
            if !form {
                session.verify_csrf(single(req.headers(), "x-csrf-token")?.ok_or(Error::Csrf)?)?;
            }
            Some(session)
        } else if form || ep.name == "session" {
            let session = auth.session(raw_cookie).await?;
            if raw_cookie != Some(session.token()) {
                fresh = Some(auth::cookie_value(Some(&session), state.secure))
            }
            Some(session)
        } else if let Some(cookie) = raw_cookie {
            auth.existing_session(cookie).await?
        } else {
            None
        };
        session.map(Credential::Session)
    } else {
        None
    };
    let (mut parts, body) = req.into_parts();
    let scoped = ep.organization_kind().is_some();
    let params = if ep.path.contains('{') {
        if (service.is_some() || scoped) && !valid_escapes(parts.uri.path()) {
            return Err(Error::NotFound);
        }
        Path::<BTreeMap<String, String>>::from_request_parts(&mut parts, &())
            .await
            .map_err(|_| {
                if service.is_some() || scoped {
                    Error::NotFound
                } else {
                    Error::Invalid("path")
                }
            })?
            .0
    } else {
        BTreeMap::new()
    };
    let mut ctx = Context {
        endpoint: ep.clone(),
        method: parts.method.clone(),
        state: state.clone(),
        params,
        credential,
        query,
        data: input::Fields::new(),
        guest_submission: None,
        path: parts.uri.path().to_owned(),
        id: id.to_owned(),
        data_scope: Default::default(),
        headers: RequestHeaders::default(),
        form,
        read_only: !mutation,
        ko: korean(language),
        language: *language,
        #[cfg(feature = "images")]
        upload: None,
        #[cfg(feature = "files")]
        files: None,
    };
    if let Some(contract) = service {
        if contract.guest.is_some() {
            ctx.session()?;
        } else if !contract.public && contract.webhook.is_none() {
            ctx.require_user()?;
        }
        if ctx
            .params
            .iter()
            .any(|(name, value)| !contract.path_kind(name).accepts(value))
        {
            return Err(Error::NotFound);
        }
        contract.bind_query(&mut ctx.query)?;
    } else if scoped
        && (!ctx.params.contains_key("org")
            || ctx
                .params
                .iter()
                .any(|(name, value)| ep.path_kind(name).is_none_or(|kind| !kind.accepts(value))))
    {
        return Err(Error::NotFound);
    }
    if mutation {
        let body_limit = service
            .and_then(|c| c.body_limit)
            .map_or(state.body_limit, |limit| limit.min(state.body_limit));
        let read_timeout = service
            .and_then(|c| c.read_timeout)
            .map_or(state.read_timeout, |limit| limit.min(state.read_timeout));
        timeout(
            read_timeout,
            read(&mut ctx, ep, Request::from_parts(parts, body), body_limit),
        )
        .await
        .map_err(|_| Error::Timeout)??;
        if form {
            let token = ctx.data.remove("csrf").ok_or(Error::Csrf)?;
            ctx.session()?
                .verify_csrf(token.as_str().ok_or(Error::Csrf)?)?;
        }
    }
    Ok((ctx, fresh, lang.is_some()))
}

async fn read(ctx: &mut Context, ep: &Endpoint, req: Request, body_limit: usize) -> Result<()> {
    let kind = ep.body;
    #[cfg(feature = "images")]
    if let BodyKind::Upload { limit } = kind {
        let (data, file) = super::upload::receive(req, limit, ctx.form).await?;
        ctx.data = data;
        ctx.upload = Some(file);
        return Ok(());
    }
    #[cfg(feature = "images")]
    if kind == BodyKind::CommandImage {
        let limit = ctx.state.command_media()?.max_upload_bytes();
        let (data, file) = super::upload::command(req, limit, body_limit).await?;
        ctx.data = data;
        ctx.upload = Some(file);
        return Ok(());
    }
    #[cfg(feature = "files")]
    if let BodyKind::Files(resource) = kind {
        ctx.require_user()?;
        let (data, files) = ctx.state.files()?.receive(req, resource, ctx.form).await?;
        ctx.data = data;
        ctx.files = Some(files);
        return Ok(());
    }
    let expected = match kind {
        #[cfg(feature = "files")]
        BodyKind::Files(_) => return Err(Error::Internal),
        BodyKind::Empty => None,
        BodyKind::Form | BodyKind::Selection => Some("application/x-www-form-urlencoded"),
        BodyKind::Json => Some("application/json"),
        #[cfg(feature = "images")]
        BodyKind::Upload { .. } | BodyKind::CommandImage => return Err(Error::Internal),
    };
    if let Some(mime) = expected
        && single(req.headers(), "content-type")?
            .and_then(|s| s.split(';').next())
            .is_none_or(|s| !s.trim().eq_ignore_ascii_case(mime))
    {
        return Err(Error::UnsupportedMedia);
    }
    let (parts, body) = req.into_parts();
    let proof = if let Some(hook) = ep.webhook() {
        if parts.headers.contains_key(header::CONTENT_ENCODING) {
            return Err(Error::UnsupportedMedia);
        }
        let mut fields = Vec::with_capacity(hook.headers.len());
        for &name in hook.headers {
            let value = single(&parts.headers, name)?
                .filter(|value| !value.trim().is_empty())
                .ok_or(Error::Forbidden)?;
            fields.push((name, value));
        }
        Some((hook, fields))
    } else {
        None
    };
    let bytes = to_bytes(body, body_limit).await.map_err(|e| {
        if e.source().is_some_and(|s| s.is::<LengthLimitError>()) {
            Error::BodyLimit
        } else {
            Error::Invalid("body interrupted")
        }
    })?;
    if let Some((hook, fields)) = proof {
        // The verifier is application code. Give it the same panic
        // boundary as a view, before even checking JSON syntax.
        guarded(async { hook.verify(&fields, &bytes) }).await?;
    }
    ctx.data = match kind {
        BodyKind::Json => input::json(&bytes)?,
        BodyKind::Form => input::encoded_with(&bytes, |name| ep.repeated.contains(name))?,
        BodyKind::Selection => input::encoded(&bytes, Some("selected"))?,
        _ if bytes.is_empty() => input::Fields::new(),
        _ => return Err(Error::Invalid("unexpected body")),
    };
    Ok(())
}

// Application code and cookies only see trusted registered tags, never a raw
// request header. At equal quality prefer the first supported language.
fn preferred(
    header: &str,
    registered: impl Fn(&str) -> Option<&'static str>,
) -> Option<&'static str> {
    let mut best = None;
    let mut highest = 0.0;
    for entry in header.split(',') {
        let mut parts = entry.split(';');
        let mut tag = parts.next()?.trim();
        let weight = match parts.next() {
            None => 1.0,
            Some(raw) => match raw
                .trim()
                .strip_prefix("q=")
                .and_then(|v| v.parse::<f32>().ok())
            {
                Some(q) if (0.0..=1.0).contains(&q) => q,
                _ => continue,
            },
        };
        if weight <= highest || parts.next().is_some() {
            continue;
        }
        loop {
            if let Some(found) = registered(tag) {
                highest = weight;
                best = Some(found);
                break;
            }
            let Some((shorter, _)) = tag.rsplit_once('-') else {
                break;
            };
            tag = shorter;
        }
    }
    best
}

pub(crate) fn korean(tag: &str) -> bool {
    tag == "ko" || tag.starts_with("ko-")
}
