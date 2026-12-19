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
}

impl Form {
    fn route(self) -> (&'static str, &'static str, Operation) {
        match self {
            Self::Signup => ("signup", "/auth/signup/", Operation::Signup),
            Self::Login => ("login", "/auth/login/", Operation::Login),
            Self::Reset => ("reset", "/auth/password/reset/", Operation::Reset),
            Self::Confirm => ("confirm", auth::CONFIRM_PATH, Operation::Confirm),
        }
    }

    fn enabled(self, config: &Accounts) -> bool {
        match self {
            Self::Login => true,
            Self::Signup => config.signup_enabled(),
            Self::Reset | Self::Confirm => config.recovery_enabled(),
        }
    }
}

pub(crate) fn register_accounts(routes: &mut Vec<Endpoint>, accounts: &Accounts, html: bool) {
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
        routes.push(Endpoint::new(
            "page_logout",
            Method::POST,
            "/auth/logout/",
            Format::Html,
            BodyKind::Form,
            None,
            logout,
        ));
    }
    for form in [Form::Signup, Form::Login, Form::Reset, Form::Confirm] {
        if !form.enabled(accounts) {
            continue;
        }
        let (name, path, operation) = form.route();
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
            routes.push(Endpoint::new(
                format!("page_{name}_post"),
                Method::POST,
                path,
                Format::Html,
                BodyKind::Form,
                None,
                move |ctx| submit(ctx, form),
            ));
        }
    }
}

fn session_response(session: &Session) -> Result<Response> {
    Response::json(
        200,
        json!({"user": session.actor(), "csrf": session.csrf()}),
    )
}

fn login_page(ctx: &Context) -> Result<Response> {
    Response::redirect(&ctx.url_for("page_login", &[])?)
}

fn home(ctx: &Context) -> Result<Response> {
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
    let query = if form == Form::Confirm {
        &["token"][..]
    } else {
        &[]
    };
    input::only(&ctx.query, query)?;
    render_form(&ctx, form, None).await
}

async fn submit(ctx: Context, form: Form) -> Result<Response> {
    match apply(&ctx, form).await {
        Err(err @ (Error::Validation(_) | Error::Duplicate)) if ctx.form => {
            render_form(&ctx, form, Some(&err)).await
        }
        Err(err) if ctx.form => Ok(response::problem(
            &err,
            ctx.request_id(),
            ctx.ko,
            Some(&ctx),
        )),
        result => result,
    }
}

async fn apply(ctx: &Context, form: Form) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    let service = ctx.auth()?;
    let fields = &ctx.data;
    let required = |key| input::required(fields, key);
    match form {
        Form::Signup => {
            let confirm = service.config().confirmation_required();
            let names = if confirm {
                &["username", "password", "password_confirm"][..]
            } else {
                &["username", "password"]
            };
            // A mixed submission with administrative fields must fail as a
            // whole, before doing any password work or creating the account.
            input::only(fields, names).map_err(|_| Error::Forbidden)?;
            let user = service
                .signup(
                    required("username")?,
                    required("password")?,
                    if confirm {
                        required("password_confirm")?
                    } else {
                        ""
                    },
                )
                .await?;
            if ctx.form {
                login_page(ctx)
            } else {
                Response::json(201, user)
            }
        }
        Form::Login => {
            input::only(fields, &["username", "password"])?;
            let session = service
                .login(ctx.session()?, required("username")?, required("password")?)
                .await?;
            let response = if ctx.form {
                home(ctx)?
            } else {
                session_response(&session)?
            };
            response.cookie(&auth::cookie_value(Some(&session), ctx.state.secure))
        }
        Form::Reset => {
            input::only(fields, &["username"])?;
            service
                .request_reset_from(required("username")?, &ctx.state.origin)
                .await?;
            if ctx.form {
                login_page(ctx)
            } else {
                Ok(Response::empty())
            }
        }
        Form::Confirm => {
            input::only(fields, &["token", "password", "password_confirm"])?;
            let changed = service
                .reset_password_for(
                    required("token")?,
                    required("password")?,
                    required("password_confirm")?,
                )
                .await?;
            let response = if ctx.form {
                login_page(ctx)?
            } else {
                Response::empty()
            };
            // All sessions of the recovered account have been revoked. Do not
            // sign a different account out of a shared browser.
            if ctx.actor().is_some_and(|actor| actor.id == changed) {
                response.cookie(&auth::cookie_value(None, ctx.state.secure))
            } else {
                Ok(response)
            }
        }
    }
}

async fn render_form(ctx: &Context, form: Form, error: Option<&Error>) -> Result<Response> {
    let service = ctx.auth()?;
    let config = service.config();
    let mut view = ctx.base();
    let (name, _, _) = form.route();
    view["kind"] = name.into();
    view["action"] = ctx.url_for(&format!("page_{name}_post"), &[])?.into();
    view["confirmation_required"] = config.confirmation_required().into();
    if matches!(form, Form::Signup | Form::Confirm) {
        view["min_password"] = config.minimum_password_chars().into();
    }
    // Do not pass the submitted map to any template, including overrides.
    view["values"] = json!({"username": ctx.data.get("username").and_then(Value::as_str)});
    if form == Form::Confirm {
        // Only a live, already issued secret can occupy the dedicated hidden
        // field. Invalid and expired links are never reflected on error pages.
        let source = if error.is_some() {
            &ctx.data
        } else {
            &ctx.query
        };
        let token = source.get("token").and_then(Value::as_str).unwrap_or("");
        if let Err(err) = service.check_reset_token(token).await {
            return Ok(response::problem(&err, ctx.request_id(), ctx.ko, Some(ctx)));
        }
        view["token"] = token.into();
    }
    view["errors"] = match error {
        Some(Error::Duplicate) => response::fields(&Error::field("username", "duplicate"), ctx.ko),
        Some(err) => response::fields(err, ctx.ko),
        None => json!([]),
    };
    ctx.render("form.html", view, error.map_or(200, Error::status))
}
