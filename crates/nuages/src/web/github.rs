//! The router applies normal Origin and CSRF checks to all three POSTs.
//! The provider GET may leave a pending confirmation but never signs in.
use super::{BodyKind, Context, Endpoint, Format, Response, account};
use crate::{
    Error, Result,
    auth::{
        cookie_value,
        github::{self, Action, Flow},
    },
    input,
    spec::{Github, Operation},
};
use axum::http::Method;
use serde_json::json;

pub(super) fn register(routes: &mut Vec<Endpoint>, html: bool) {
    for (op, name, path) in [
        (Github::Start, "github_start", "/auth/github/start/"),
        (Github::Confirm, "github_confirm", "/auth/github/confirm/"),
        (Github::Unlink, "github_unlink", "/auth/github/unlink/"),
    ] {
        routes.push(Endpoint::new(
            name,
            Method::POST,
            format!("/api{path}"),
            Format::Api,
            BodyKind::Json,
            Some(Operation::Github(op)),
            move |ctx| post(ctx, op),
        ));
        if html {
            routes.push(Endpoint::new(
                format!("page_{name}"),
                Method::POST,
                path,
                Format::Html,
                BodyKind::Form,
                None,
                move |ctx| post(ctx, op),
            ));
        }
    }
    routes.push(Endpoint::new(
        "github_callback",
        Method::GET,
        github::CALLBACK,
        Format::Api,
        BodyKind::Empty,
        Some(Operation::Github(Github::Callback)),
        callback,
    ));
    routes.push(Endpoint::new(
        "github_pending",
        Method::GET,
        "/api/auth/github/pending/",
        Format::Api,
        BodyKind::Empty,
        Some(Operation::Github(Github::Pending)),
        pending,
    ));
    if html {
        routes.push(Endpoint::new(
            "page_github",
            Method::GET,
            "/auth/github/",
            Format::Html,
            BodyKind::Empty,
            None,
            settings,
        ));
        routes.push(Endpoint::new(
            "page_github_pending",
            Method::GET,
            "/auth/github/confirm/",
            Format::Html,
            BodyKind::Empty,
            None,
            pending,
        ));
    }
}

fn flow(ctx: &Context) -> Result<Flow<'_>> {
    ctx.auth()?.github(&ctx.state.origin, ctx.session()?)
}

async fn settings(ctx: Context) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    let mut view = ctx.base();
    view["linked"] = flow(&ctx)?.linked().await?.into();
    view["unlink"] = ctx.url_for("page_github_unlink", &[])?.into();
    ctx.render("github.html", view, 200)
}

async fn callback(ctx: Context) -> Result<Response> {
    let destination = ctx.auth()?.config().github_destination();
    let result = async {
        input::only(
            &ctx.query,
            &["state", "code", "error", "error_description", "error_uri"],
        )?;
        let state = input::required(&ctx.query, "state")?;
        let code = if ctx.query.keys().any(|name| name.starts_with("error")) {
            None
        } else {
            ctx.query.get("code").and_then(|v| v.as_str())
        };
        flow(&ctx)?
            .callback(state.to_owned(), code.map(str::to_owned))
            .await
    }
    .await;
    // Clear code and state from the address bar on success and denial.
    // Never forward a provider error, a request URL or a confirmation ticket.
    match result {
        Ok(()) => Response::redirect(destination),
        Err(Error::Validation(_) | Error::LoginRequired | Error::Invalid(_)) => {
            Response::redirect(&format!("{destination}?denied=1"))
        }
        Err(e) => Err(e),
    }
}

async fn pending(ctx: Context) -> Result<Response> {
    input::only(&ctx.query, &["denied"])?;
    if ctx.query.contains_key("denied") {
        return Err(github::denied());
    }
    let pending = flow(&ctx)?.pending().await?;
    if !ctx.form {
        return ctx.json(pending);
    }
    let mut view = ctx.base();
    view["pending"] = json!(pending);
    view["confirm"] = ctx.url_for("page_github_confirm", &[])?.into();
    ctx.render("github.html", view, 200)
}

fn action(ctx: &Context) -> Result<Action> {
    match input::required(&ctx.data, "action")? {
        "login" => Ok(Action::Login),
        "link" => Ok(Action::Link),
        _ => Err(Error::field("action", "invalid_input")),
    }
}

async fn post(ctx: Context, op: Github) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    let flow = flow(&ctx)?;
    let session = match op {
        Github::Start => {
            input::only(&ctx.data, &["action"])?;
            let url = flow.begin(action(&ctx)?).await?;
            if !ctx.form {
                return ctx.json(json!({"authorization_url":url}));
            }
            // Keep form-action 'self' intact. Navigate via a link instead
            // of a cross-origin redirect from a credential-bearing POST.
            let mut view = ctx.base();
            view["authorization_url"] = url.into();
            return ctx.render("github.html", view, 200);
        }
        Github::Confirm => {
            let action = action(&ctx)?;
            let password = match action {
                Action::Login => {
                    input::only(&ctx.data, &["action", "ticket"])?;
                    None
                }
                Action::Link => {
                    input::only(&ctx.data, &["action", "ticket", "password"])?;
                    Some(input::required(&ctx.data, "password")?)
                }
            };
            flow.confirm(action, input::required(&ctx.data, "ticket")?, password)
                .await?
        }
        Github::Unlink => {
            input::only(&ctx.data, &["password"])?;
            flow.unlink(input::required(&ctx.data, "password")?).await?;
            None
        }
        _ => return Err(Error::Internal),
    };
    let response = match (&session, ctx.form) {
        (Some(_), true) => account::home(&ctx)?,
        (Some(session), false) => account::session_response(session)?,
        (None, true) => account::login_page(&ctx)?,
        (None, false) => Response::empty(),
    };
    response.cookie(&cookie_value(session.as_ref(), ctx.state.secure))
}
