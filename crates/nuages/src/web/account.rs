//! HTML and JSON share one credential binder and the same account services.
//! Origin and CSRF are checked by dispatch, including login and signup.

use axum::http::Method;
use serde_json::{Value, json};

use super::{BodyKind, Context, Endpoint, Format, Response, response};
use crate::{
    Error, Result,
    auth::{self, Accounts, Session},
    input,
    spec::Operation,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Signup,
    Login,
    Reset,
    Confirm,
    EmailChange,
    EmailConfirm,
}

impl Form {
    fn route(self, accounts: &Accounts) -> (&'static str, &'static str, Operation) {
        match self {
            Self::Signup if accounts.email_login() => {
                ("signup", "/auth/signup/", Operation::EmailSignup)
            }
            Self::Signup => ("signup", "/auth/signup/", Operation::Signup),
            Self::Login => ("login", "/auth/login/", Operation::Login),
            Self::Reset => ("reset", "/auth/password/reset/", Operation::Reset),
            Self::Confirm => ("confirm", auth::CONFIRM_PATH, Operation::Confirm),
            Self::EmailChange => (
                "email_change",
                "/auth/email/change/",
                Operation::EmailChange,
            ),
            Self::EmailConfirm => ("email_confirm", auth::VERIFY_PATH, Operation::EmailConfirm),
        }
    }

    fn profile(self, config: &Accounts) -> Option<&crate::Form> {
        match self {
            Self::Signup if !config.email_login() => config.profile_form(),
            Self::EmailConfirm if config.email_login() && config.signup_enabled() => {
                config.profile_form()
            }
            _ => None,
        }
    }

    fn enabled(self, config: &Accounts) -> bool {
        match self {
            Self::Login => true,
            Self::Signup => config.signup_enabled(),
            Self::Reset | Self::Confirm => config.recovery_enabled(),
            Self::EmailChange | Self::EmailConfirm => config.verification_enabled(),
        }
    }
}

pub(crate) fn register_accounts(routes: &mut Vec<Endpoint>, accounts: &Accounts, html: bool) {
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    if accounts.social_providers().next().is_some() {
        super::social::register_methods(routes, html);
        for kind in accounts.social_providers() {
            super::social::register(routes, html, kind, accounts);
        }
    }
    routes.push(Endpoint::new(
        "session",
        Method::GET,
        "/api/session/",
        Format::Api,
        BodyKind::Empty,
        Some(Operation::Session),
        |ctx| async move {
            input::only(&ctx.query, &[])?;
            session_response(ctx.session()?)
        },
    ));
    routes.push(Endpoint::new(
        "logout",
        Method::POST,
        "/api/auth/logout/",
        Format::Api,
        BodyKind::Empty,
        Some(Operation::Logout),
        logout,
    ));
    if html {
        let mut page_logout = Endpoint::new(
            "page_logout",
            Method::POST,
            "/auth/logout/",
            Format::Html,
            BodyKind::Form,
            None,
            logout,
        );
        page_logout.write_alias = Some("logout");
        routes.push(page_logout);
    }
    for form in [
        Form::Signup,
        Form::Login,
        Form::Reset,
        Form::Confirm,
        Form::EmailChange,
        Form::EmailConfirm,
    ] {
        if !form.enabled(accounts) {
            continue;
        }
        let (name, path, operation) = form.route(accounts);
        routes.push(Endpoint::new(
            name,
            Method::POST,
            format!("/api{path}"),
            Format::Api,
            BodyKind::Json,
            Some(operation),
            move |ctx| submit(ctx, form),
        ));
        if html {
            routes.push(Endpoint::new(
                format!("page_{name}"),
                Method::GET,
                path,
                Format::Html,
                BodyKind::Empty,
                None,
                move |ctx| page(ctx, form),
            ));
            let mut endpoint = Endpoint::new(
                format!("page_{name}_post"),
                Method::POST,
                path,
                Format::Html,
                BodyKind::Form,
                None,
                move |ctx| submit(ctx, form),
            );
            endpoint.write_alias = Some(name);
            if let Some(profile) = form.profile(accounts) {
                endpoint.repeated.include("", profile);
            }
            routes.push(endpoint);
        }
    }
}

pub(super) fn session_response(session: &Session) -> Result<Response> {
    Response::json(
        200,
        json!({"user": session.actor(), "csrf": session.csrf()}),
    )
}

pub(super) fn login_page(ctx: &Context) -> Result<Response> {
    Response::redirect(&ctx.url_for("page_login", &[])?)
}

pub(super) fn signed_in(ctx: &Context, _session: &Session) -> Result<Response> {
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    {
        if let Some(kind) = _session.resume {
            return Response::redirect(ctx.auth()?.config().social_destination(kind));
        }
        if ctx.state.home.is_none() && ctx.auth()?.config().social_providers().next().is_some() {
            return Response::redirect(&ctx.url_for("page_methods", &[])?);
        }
    }
    home(ctx)
}

pub(super) fn home(ctx: &Context) -> Result<Response> {
    match ctx.state.home.as_deref() {
        Some(path) => Response::redirect(path),
        None => login_page(ctx),
    }
}

async fn logout(ctx: Context) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    input::only(&ctx.data, &[])?;
    ctx.auth()?.logout(ctx.session()?).await?;
    let response = if ctx.form {
        home(&ctx)?
    } else {
        Response::empty()
    };
    response.cookie(&auth::cookie_value(None, ctx.state.secure))
}

async fn page(ctx: Context, form: Form) -> Result<Response> {
    if form == Form::EmailChange {
        ctx.require_user()?;
    }
    let query = if matches!(form, Form::Confirm | Form::EmailConfirm) {
        &["token"][..]
    } else {
        &[]
    };
    input::only(&ctx.query, query)?;
    render_form(&ctx, form, None).await
}

fn email_requested(ctx: &Context) -> Result<Response> {
    if ctx.form {
        ctx.render("email_sent.html", ctx.base(), 202)
    } else {
        Response::json(202, json!({"status":"pending"}))
    }
}

async fn submit(ctx: Context, form: Form) -> Result<Response> {
    match apply(&ctx, form).await {
        Err(
            err @ (Error::Validation(_) | Error::Duplicate | Error::Conflict("duplicate_profile")),
        ) if ctx.form => render_form(&ctx, form, Some(&err)).await,
        Err(err) if ctx.form => Ok(response::problem(
            &err,
            ctx.request_id(),
            ctx.ko,
            Some(&ctx),
        )),
        result => result,
    }
}

impl Context {
    pub(super) fn link_text(&self, kind: &str) -> Option<auth::LinkText> {
        #[cfg(feature = "i18n")]
        {
            let (subject, body) = self.locale().mail_copy(kind)?;
            Some(auth::LinkText {
                subject: subject.to_owned(),
                body: body.to_owned(),
            })
        }
        #[cfg(not(feature = "i18n"))]
        {
            let _ = kind;
            None
        }
    }
}

// Keep the profile payload unbound. Only the signup service knows when
// a proof creates an account and can validate it with the correct actor.
// The remaining namespace is available to the social admission form.
pub(super) fn signup_parts(
    fields: &input::Fields,
    credentials: &[&str],
    profile: Option<&crate::Form>,
) -> (input::Fields, input::Fields) {
    fields
        .iter()
        .filter(|(key, _)| !credentials.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .partition(|(key, _)| profile.is_some_and(|form| form.accepts(key)))
}

// Do not send the complete request map to a template or widget override.
// Only explicitly readable form controls can be redisplayed on a retry.
pub(super) fn signup_fields<'a>(
    forms: impl IntoIterator<Item = &'a crate::Form>,
    submitted: Option<&input::Fields>,
    values: &mut Value,
) -> Value {
    let mut fields = vec![];
    for form in forms {
        fields.extend(form.widgets(None));
        if let Some(submitted) = submitted {
            for item in &form.fields {
                if item.field.readable
                    && let Some(value) = submitted.get(item.field.name)
                {
                    values[item.field.name] = value.clone();
                }
            }
        }
    }
    Value::Array(fields)
}

pub(super) fn form_errors(ctx: &Context, error: Option<&Error>) -> Value {
    match error {
        Some(Error::Duplicate) => response::fields(&Error::field("username", "duplicate"), ctx.ko),
        Some(Error::Conflict("duplicate_profile")) => {
            response::fields(&Error::field("", "duplicate_profile"), ctx.ko)
        }
        Some(err) => response::fields(err, ctx.ko),
        None => json!([]),
    }
}

async fn apply(ctx: &Context, form: Form) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    let service = ctx.auth()?;
    let fields = &ctx.data;
    let required = |key| input::required(fields, key);
    let current_password = || {
        fields
            .contains_key("password")
            .then(|| required("password"))
            .transpose()
    };
    let login = service.config().login_field();
    match form {
        Form::Signup => {
            let confirm = service.config().confirmation_required();
            let email = service.config().email_login();
            let mut names = vec!["username", "password"];
            if confirm {
                names.push("password_confirm");
            }
            if email {
                names.push("email");
            }
            // A mixed submission with administrative fields must fail as a
            // whole, before doing any password work or creating the account.
            let (profile, unknown) = signup_parts(fields, &names, form.profile(service.config()));
            if !unknown.is_empty() {
                return Err(Error::Forbidden);
            }
            let username = required("username")?;
            let password = required("password")?;
            let confirmation = if confirm {
                required("password_confirm")?
            } else {
                ""
            };
            if email {
                service
                    .request_email_signup_with(
                        username,
                        required("email")?,
                        password,
                        confirmation,
                        ctx.link_text("verify"),
                    )
                    .await?;
                return email_requested(ctx);
            }
            let user = service
                .signup_for(username, password, confirmation, ctx, &profile)
                .await?;
            if ctx.form {
                login_page(ctx)
            } else {
                Response::json(201, user)
            }
        }
        Form::Login => {
            let factor = if service.config().staff_mfa_enabled() {
                input::only(fields, &[login, "password", "factor"])?;
                match fields.get("factor") {
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => return Err(Error::field("factor", "invalid_factor")),
                    None => "",
                }
            } else {
                input::only(fields, &[login, "password"])?;
                ""
            };
            let session = service
                .login_with_factor(
                    ctx.session()?,
                    required(login)?,
                    required("password")?,
                    factor,
                )
                .await?;
            let response = if ctx.form {
                signed_in(ctx, &session)?
            } else {
                session_response(&session)?
            };
            response.cookie(&auth::cookie_value(Some(&session), ctx.state.secure))
        }
        Form::Reset => {
            input::only(fields, &[login])?;
            service
                .request_reset_with(required(login)?, ctx.link_text("reset"))
                .await?;
            if ctx.form {
                login_page(ctx)
            } else {
                Ok(Response::empty())
            }
        }
        Form::EmailChange => {
            ctx.require_user()?;
            input::only(fields, &["email", "password"])?;
            service
                .request_email_change_with(
                    ctx.session()?,
                    required("email")?,
                    current_password()?,
                    ctx.link_text("verify"),
                )
                .await?;
            email_requested(ctx)
        }
        Form::Confirm | Form::EmailConfirm => {
            let changed = if form == Form::EmailConfirm {
                let (profile, unknown) = signup_parts(
                    fields,
                    &["token", "password"],
                    form.profile(service.config()),
                );
                if !unknown.is_empty() {
                    return Err(Error::Invalid("unknown field"));
                }
                service
                    .confirm_email_profile_for(
                        required("token")?,
                        current_password()?,
                        Some((ctx.session()?, &ctx.state.origin)),
                        ctx,
                        &profile,
                    )
                    .await?
            } else {
                input::only(fields, &["token", "password", "password_confirm"])?;
                service
                    .reset_password_for(
                        required("token")?,
                        required("password")?,
                        required("password_confirm")?,
                    )
                    .await?
            };
            after_change(ctx, changed)
        }
    }
}

// Only the changed account has been revoked. Do not discard a different
// user's cookie when recovering on a shared computer.
pub(super) fn after_change(ctx: &Context, changed: i64) -> Result<Response> {
    let response = if ctx.form {
        login_page(ctx)?
    } else {
        Response::empty()
    };
    if ctx.actor().is_some_and(|actor| actor.id == changed) {
        response.cookie(&auth::cookie_value(None, ctx.state.secure))
    } else {
        Ok(response)
    }
}

async fn render_form(ctx: &Context, form: Form, error: Option<&Error>) -> Result<Response> {
    let service = ctx.auth()?;
    let config = service.config();
    let mut view = ctx.base();
    let (name, _, _) = form.route(config);
    view["kind"] = name.into();
    view["action"] = ctx.url_for(&format!("page_{name}_post"), &[])?.into();
    view["confirmation_required"] = config.confirmation_required().into();
    view["email_login"] = config.email_login().into();
    view["staff_mfa"] = config.staff_mfa_enabled().into();
    #[cfg(any(feature = "github", feature = "google", feature = "microsoft"))]
    if form == Form::EmailChange && config.social_access_enabled() {
        let methods = service
            .access(&ctx.state.origin, ctx.session()?)
            .methods()
            .await?;
        view["passwordless"] = (!methods.has_password).into();
        view["needs_reauth"] = (!methods.has_password && !methods.recent).into();
    }
    if matches!(form, Form::Signup | Form::Confirm) {
        view["min_password"] = config.minimum_password_chars().into();
    }
    // Do not pass the submitted map to any template, including overrides.
    view["values"] = json!({"username": ctx.data.get("username").and_then(Value::as_str)});
    let mut profile = form.profile(config);
    if matches!(form, Form::Confirm | Form::EmailConfirm) {
        // Only a live, already issued secret can occupy the dedicated hidden
        // field. Invalid and expired links are never reflected on error pages.
        let source = if error.is_some() {
            &ctx.data
        } else {
            &ctx.query
        };
        let token = source.get("token").and_then(Value::as_str).unwrap_or("");
        let valid = if form == Form::EmailConfirm {
            service
                .email_token_kind(token, ctx.session()?, &ctx.state.origin)
                .await
                .map(|(bound, signup)| {
                    view["passwordless"] = bound.into();
                    if !signup {
                        profile = None;
                    }
                })
        } else {
            service.check_reset_token(token).await
        };
        if let Err(err) = valid {
            return Ok(response::problem(&err, ctx.request_id(), ctx.ko, Some(ctx)));
        }
        view["token"] = token.into();
    }
    if let Some(profile) = profile {
        let fields = signup_fields([profile], error.map(|_| &ctx.data), &mut view["values"]);
        view["signup_inputs"] = fields;
    }
    view["errors"] = form_errors(ctx, error);
    ctx.render("form.html", view, error.map_or(200, Error::status))
}
