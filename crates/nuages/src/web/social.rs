//! The router applies normal Origin and CSRF checks to every POST.
//! The provider GET may leave a pending confirmation but never signs in.
mod methods;
mod pages;
use super::{BodyKind, Context, Endpoint, Format, Response, account};
use crate::{
    Error, Result,
    auth::{
        cookie_value,
        social::{Action, Flow, Kind},
    },
    input,
    spec::{Operation, SocialStep},
};
use axum::http::Method;
pub(super) use methods::register_methods;
use serde_json::{Value, json};

pub(super) fn register(
    routes: &mut Vec<Endpoint>,
    html: bool,
    kind: Kind,
    accounts: &crate::auth::Accounts,
) {
    let verify = accounts.allows_social_signup() && accounts.email_login();
    let slug = kind.slug();
    for (step, suffix) in [
        (SocialStep::Start, "start"),
        (SocialStep::Confirm, "confirm"),
        (SocialStep::Unlink, "unlink"),
        (SocialStep::Verify, "verify"),
    ] {
        if matches!(step, SocialStep::Verify) && !verify {
            continue;
        }
        let name = format!("{slug}_{suffix}");
        let path = format!("/auth/{slug}/{suffix}/");
        routes.push(Endpoint::new(
            &name,
            Method::POST,
            format!("/api{path}"),
            Format::Api,
            BodyKind::Json,
            Some(Operation::Social(kind, step)),
            move |ctx| post(ctx, kind, step),
        ));
        if html {
            let mut endpoint = Endpoint::new(
                format!("page_{name}"),
                Method::POST,
                path,
                Format::Html,
                BodyKind::Form,
                None,
                move |ctx| post(ctx, kind, step),
            );
            if matches!(step, SocialStep::Confirm)
                && let Some(form) = accounts.social_form()
            {
                endpoint.repeated.include("", form);
                if let Some(profile) = accounts.profile_form() {
                    endpoint.repeated.include("", profile);
                }
            }
            routes.push(endpoint);
        }
    }
    routes.push(Endpoint::new(
        format!("{slug}_callback"),
        Method::GET,
        kind.callback(),
        Format::Api,
        BodyKind::Empty,
        Some(Operation::Social(kind, SocialStep::Callback)),
        move |ctx| callback(ctx, kind),
    ));
    routes.push(Endpoint::new(
        format!("{slug}_pending"),
        Method::GET,
        format!("/api/auth/{slug}/pending/"),
        Format::Api,
        BodyKind::Empty,
        Some(Operation::Social(kind, SocialStep::Pending)),
        move |ctx| pending(ctx, kind),
    ));
    if html {
        if verify {
            routes.push(Endpoint::new(
                format!("page_{slug}_verify_form"),
                Method::GET,
                format!("/auth/{slug}/verify/"),
                Format::Html,
                BodyKind::Empty,
                None,
                move |ctx| pages::verify(ctx, kind),
            ));
        }
        routes.push(Endpoint::new(
            format!("page_{slug}"),
            Method::GET,
            format!("/auth/{slug}/"),
            Format::Html,
            BodyKind::Empty,
            None,
            move |ctx| async move { pages::settings(&ctx, kind, None).await },
        ));
        routes.push(Endpoint::new(
            format!("page_{slug}_pending"),
            Method::GET,
            format!("/auth/{slug}/confirm/"),
            Format::Html,
            BodyKind::Empty,
            None,
            move |ctx| pending(ctx, kind),
        ));
    }
}

pub(super) fn layout(ctx: &Context, mut layout: Value) -> Value {
    let Ok(auth) = ctx.auth() else {
        return layout;
    };
    for name in ["methods", "recover", "set_password", "recovery_key"] {
        if let Ok(url) = ctx.url_for(&format!("page_{name}"), &[]) {
            layout["urls"][name] = url.into();
        }
    }
    let mut providers = Vec::new();
    for kind in auth.config().social_providers() {
        let slug = kind.slug();
        let (Ok(settings), Ok(start)) = (
            ctx.url_for(&format!("page_{slug}"), &[]),
            ctx.url_for(&format!("page_{slug}_start"), &[]),
        ) else {
            continue;
        };
        providers.push(json!({
            "slug":slug, "label":kind.label(), "login_prefix":kind.login_prefix(),
            "settings":settings, "start":start, "signup":auth.config().allows_social_signup()
        }));
        // Keep named URLs available to applications overriding the built-ins.
        layout["urls"][slug] = settings.into();
        layout["urls"][format!("{slug}_start")] = start.into();
    }
    layout["social_providers"] = Value::Array(providers);
    layout
}

fn view(ctx: &Context, kind: Kind) -> Result<Value> {
    let mut view = ctx.base();
    view["provider"] = view["social_providers"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["slug"] == kind.slug()))
        .cloned()
        .ok_or(Error::Internal)?;
    Ok(view)
}

fn flow(ctx: &Context, kind: Kind) -> Result<Flow<'_>> {
    ctx.auth()?.social(kind, &ctx.state.origin, ctx.session()?)
}

async fn callback(ctx: Context, kind: Kind) -> Result<Response> {
    let destination = ctx.auth()?.config().social_destination(kind);
    let result = async {
        let state = input::required(&ctx.query, "state")?;
        // Spend a valid state even for a denied or malformed response.
        // Metadata never selects an account, issuer or redirect destination.
        let code = if ctx
            .query
            .keys()
            .any(|name| name.starts_with("error") || !kind.accepts_parameter(name))
        {
            None
        } else {
            ctx.query.get("code").and_then(Value::as_str)
        };
        let issuer = ctx.query.get("iss").and_then(Value::as_str);
        flow(&ctx, kind)?
            .callback(
                state.to_owned(),
                code.map(str::to_owned),
                issuer.map(str::to_owned),
            )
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

async fn pending(ctx: Context, kind: Kind) -> Result<Response> {
    input::only(&ctx.query, &["denied"])?;
    if ctx.query.contains_key("denied") {
        return Err(kind.denied());
    }
    let pending = flow(&ctx, kind)?.pending().await?;
    if !ctx.form {
        return ctx.json(pending);
    }
    pages::confirmation(&ctx, kind, pending, None).await
}

fn action(ctx: &Context) -> Result<Action> {
    Action::parse(input::required(&ctx.data, "action")?)
}

fn password(ctx: &Context) -> Result<Option<&str>> {
    ctx.data
        .contains_key("password")
        .then(|| input::required(&ctx.data, "password"))
        .transpose()
}

async fn post(ctx: Context, kind: Kind, step: SocialStep) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    match apply(&ctx, kind, step).await {
        Err(
            e @ (Error::Validation(_) | Error::Duplicate | Error::Conflict("duplicate_profile")),
        ) if ctx.form => match step {
            SocialStep::Confirm => pages::retry(&ctx, kind, e).await,
            SocialStep::Unlink => pages::settings(&ctx, kind, Some(&e)).await,
            _ => Err(e),
        },
        response => response,
    }
}

async fn apply(ctx: &Context, kind: Kind, step: SocialStep) -> Result<Response> {
    let flow = flow(ctx, kind)?;
    let session = match step {
        SocialStep::Start => {
            input::only(&ctx.data, &["action"])?;
            let url = flow.begin(action(ctx)?).await?;
            if !ctx.form {
                return ctx.json(json!({"authorization_url":url}));
            }
            // Keep form-action 'self' intact. Navigate via a link instead
            // of a cross-origin redirect from a credential-bearing POST.
            let mut view = view(ctx, kind)?;
            view["authorization_url"] = url.into();
            return ctx.render(kind.template(), view, 200);
        }
        SocialStep::Confirm => {
            let action = action(ctx)?;
            let ticket = input::required(&ctx.data, "ticket")?;
            let password = match action {
                Action::Signup => return signup(ctx, &flow, ticket).await,
                Action::Email => {
                    input::only(&ctx.data, &["action", "ticket", "email"])?;
                    flow.request_email(
                        ticket,
                        input::required(&ctx.data, "email")?,
                        ctx.link_text("verify"),
                    )
                    .await?;
                    if ctx.form {
                        let mut data = view(ctx, kind)?;
                        data["sent"] = true.into();
                        return ctx.render(kind.template(), data, 202);
                    }
                    let mut response = Response::empty();
                    *response.0.status_mut() = axum::http::StatusCode::ACCEPTED;
                    return Ok(response);
                }
                Action::Login | Action::Reauth | Action::Connect => {
                    input::only(&ctx.data, &["action", "ticket"])?;
                    None
                }
                Action::Link => {
                    input::only(&ctx.data, &["action", "ticket", "password"])?;
                    password(ctx)?
                }
            };
            let session = flow.confirm(action, ticket, password).await?;
            if matches!(action, Action::Reauth) {
                if ctx.form {
                    return Response::redirect(&ctx.url_for("page_methods", &[])?);
                }
                return Ok(Response::empty());
            }
            session
        }
        SocialStep::Verify => {
            input::only(&ctx.data, &["token"])?;
            flow.verify_email(input::required(&ctx.data, "token")?)
                .await?;
            if ctx.form {
                return Response::redirect(ctx.auth()?.config().social_destination(kind));
            }
            return Ok(Response::empty());
        }
        SocialStep::Unlink => {
            input::only(&ctx.data, &["password"])?;
            flow.unlink(password(ctx)?).await?;
            None
        }
        _ => return Err(Error::Internal),
    };
    let response = match (&session, ctx.form) {
        (Some(session), true) => account::signed_in(ctx, session)?,
        (Some(session), false) => account::session_response(session)?,
        (None, true) => account::login_page(ctx)?,
        (None, false) => Response::empty(),
    };
    response.cookie(&cookie_value(session.as_ref(), ctx.state.secure))
}

async fn signup(ctx: &Context, flow: &Flow<'_>, ticket: &str) -> Result<Response> {
    let config = ctx.auth()?.config();
    let form = config.social_form().ok_or(Error::Forbidden)?;
    let username = ctx
        .data
        .contains_key("username")
        .then(|| input::required(&ctx.data, "username"))
        .transpose()?;
    let (profile, admission) = account::signup_parts(
        &ctx.data,
        &["action", "ticket", "username"],
        config.profile_form(),
    );
    form.bind(&admission, ctx.form, None)?;
    let (session, key) = flow.signup_for(ticket, username, ctx, &profile).await?;
    let response = if ctx.form {
        methods::page(ctx, &session, Some(&key), None, 201).await?
    } else {
        Response::json(
            201,
            json!({"user":session.actor(),"csrf":session.csrf(),"recovery_key":key}),
        )?
    };
    response.cookie(&cookie_value(Some(&session), ctx.state.secure))
}
