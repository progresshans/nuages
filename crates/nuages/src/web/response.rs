use axum::{
    Json,
    body::Body,
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect},
};
use serde::Serialize;
use serde_json::{Value, json};

mod download;

use super::Context;
use crate::{Error, Result, auth};

/// The application can construct a response without importing the HTTP engine.
pub struct Response(pub(crate) axum::response::Response, Option<Value>);

pub(super) fn application_header(
    name: &str,
    value: &str,
) -> Result<(header::HeaderName, HeaderValue)> {
    let invalid = || Error::Invalid("response header");
    let name = header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
    let allowed = matches!(name.as_str(), "etag" | "last-modified" | "server-timing")
        || name
            .as_str()
            .strip_prefix("x-app-")
            .is_some_and(|suffix| !suffix.is_empty());
    if !allowed || value.chars().any(char::is_control) {
        return Err(invalid());
    }
    let value = HeaderValue::from_str(value).map_err(|_| invalid())?;
    Ok((name, value))
}

impl Response {
    pub fn json<T: Serialize>(status: u16, value: T) -> Result<Self> {
        let status = StatusCode::from_u16(status).map_err(|_| Error::Internal)?;
        // Keep the exact value until the route has checked it. Never parse
        // serialized bytes or invoke user serialization a second time.
        let value = serde_json::to_value(value)?;
        Ok(Self((status, Json(&value)).into_response(), Some(value)))
    }

    pub(crate) fn json_value(&self) -> Option<&Value> {
        self.1.as_ref()
    }

    /// Download a JSON response. Use an ASCII basename and a .json suffix.
    /// The caller selects the authorized data and the page size.
    pub fn json_attachment(name: &str, value: impl Serialize) -> Result<Self> {
        let disposition = download::disposition(name, Some("json"))?;
        let mut response = Self::json(200, value)?;
        response
            .0
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, disposition);
        Ok(response)
    }

    /// Add an ETag, Last-Modified, Server-Timing or application-owned
    /// X-App-* header. Transport, security, cache and cookie policies are
    /// owned by Nuages and cannot be replaced here.
    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self> {
        let (name, value) = application_header(name, value)?;
        self.0.headers_mut().insert(name, value);
        Ok(self)
    }

    pub fn empty() -> Self {
        Self(StatusCode::NO_CONTENT.into_response(), None)
    }

    pub fn html(status: u16, text: String) -> Result<Self> {
        let status = StatusCode::from_u16(status).map_err(|_| Error::Internal)?;
        Ok(Self((status, Html(text)).into_response(), None))
    }

    pub fn redirect(location: &str) -> Result<Self> {
        if !location.starts_with('/')
            || location.starts_with("//")
            || location.contains('\\')
            || location.chars().any(char::is_control)
            || HeaderValue::from_str(location).is_err()
        {
            return Err(Error::Invalid("redirect"));
        }
        Ok(Self(Redirect::to(location).into_response(), None))
    }

    pub(crate) fn bytes(data: impl Into<Body>, mime: &'static str) -> Self {
        let mut response = axum::response::Response::new(data.into());
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
        Self(response, None)
    }

    pub(crate) fn cookie(mut self, value: &str) -> Result<Self> {
        self.0.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_str(value).map_err(|_| Error::Internal)?,
        );
        Ok(self)
    }
}

fn title(error: &Error, ko: bool) -> &'static str {
    let pair = match error {
        Error::Invalid(_) => ("잘못된 요청입니다.", "Invalid request"),
        Error::Validation(_) => ("입력을 확인하세요.", "Check your input"),
        Error::Duplicate => ("이미 사용 중입니다.", "Already in use"),
        Error::Conflict(_) => (
            "요청을 현재 상태에 적용할 수 없습니다.",
            "Request conflicts with the current state",
        ),
        Error::StaleVersion => (
            "다른 변경이 있습니다. 새로고침 후 다시 시도하세요.",
            "This item has changed. Reload and try again.",
        ),
        Error::Forbidden => ("이 작업을 수행할 권한이 없습니다.", "Permission denied"),
        Error::LoginRequired => ("로그인이 필요합니다.", "Sign in to continue"),
        Error::Csrf => (
            "페이지를 새로고침한 뒤 다시 시도하세요.",
            "Reload the page and try again",
        ),
        Error::NotFound => ("찾을 수 없습니다.", "Not found"),
        Error::Method => ("사용할 수 없는 요청 방식입니다.", "Method not allowed"),
        Error::RateLimited(_) => (
            "잠시 후 다시 시도하세요.",
            "Too many attempts. Try again later.",
        ),
        Error::BodyLimit => ("요청이 너무 큽니다.", "Request too large"),
        Error::UnsupportedMedia => ("지원하지 않는 형식입니다.", "Unsupported media type"),
        Error::CommitUnknown => (
            "저장 여부를 확인한 후 다시 시도하세요.",
            "Check the result before retrying",
        ),
        Error::Unavailable => ("잠시 후 다시 시도하세요.", "Service unavailable"),
        Error::Timeout => ("요청 시간이 초과되었습니다.", "Request timed out"),
        Error::Cancelled => ("요청이 취소되었습니다.", "Request cancelled"),
        Error::Constraint => ("다른 데이터와 충돌합니다.", "Data conflict"),
        _ => (
            "요청을 처리하지 못했습니다.",
            "Could not process this request",
        ),
    };
    if ko { pair.0 } else { pair.1 }
}

pub(crate) fn fields(err: &Error, ko: bool) -> Value {
    field_messages(err, |issue| auth::message(issue.code, ko))
}

fn field_messages<'a>(
    err: &Error,
    translate: impl Fn(&crate::FieldError) -> Option<&'a str>,
) -> Value {
    let Error::Validation(problems) = err else {
        return json!([]);
    };
    Value::Array(
        problems
            .iter()
            .map(|f| {
                let mut value = json!(f);
                if let Some(message) = translate(f) {
                    value["message"] = message.into();
                }
                value
            })
            .collect(),
    )
}

pub(crate) fn problem(error: &Error, id: &str, ko: bool, html: Option<&Context>) -> Response {
    localized_problem(
        error,
        id,
        ko,
        html,
        #[cfg(feature = "i18n")]
        html.map(Context::locale),
        #[cfg(feature = "i18n")]
        html.and_then(|ctx| ctx.endpoint.translation_scope.as_deref()),
    )
}

pub(super) fn localized_problem(
    error: &Error,
    id: &str,
    ko: bool,
    html: Option<&Context>,
    #[cfg(feature = "i18n")] locale: Option<crate::Localizer<'_>>,
    #[cfg(feature = "i18n")] scope: Option<&crate::i18n::Scope>,
) -> Response {
    let status = error.status();
    let code = error.code();
    let message = title(error, ko);
    #[cfg(feature = "i18n")]
    let message = locale.and_then(|l| l.error(code)).unwrap_or(message);
    let detail = field_messages(error, |issue| {
        #[cfg(feature = "i18n")]
        if let Some(locale) = locale {
            let field = issue
                .path
                .get(2)
                .or_else(|| issue.path.first())
                .map(String::as_str);
            let scope = scope.map(|source| source.for_path(&issue.path));
            let key = crate::i18n::Key::error(scope, field, issue.code);
            if let Some(message) = locale.translated(&key) {
                return Some(message);
            }
        }
        auth::message(issue.code, ko)
    });
    let render = html.and_then(|ctx| {
        let mut data = ctx.base();
        data["status"] = status.into();
        data["code"] = code.into();
        data["message"] = message.into();
        data["errors"] = detail.clone();
        ctx.render("error.html", data, status).ok()
    });
    let mut response = render.unwrap_or_else(|| {
        let body = json!({
            "type":format!("/problems/{code}"), "status":status,
            "title":message, "code":code, "errors":detail,"request_id":id,
        });
        let mut r = Json(body).into_response();
        *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        Response(r, None)
    });
    response
        .0
        .extensions_mut()
        .insert(crate::operations::log::Failure::from_error(error));
    let headers = response.0.headers_mut();
    if status == 401 {
        headers.insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Session realm=\"Nuages\""),
        );
    }
    if let Error::RateLimited(delay) = error {
        headers.insert(header::RETRY_AFTER, (*delay).into());
    }
    response
}
