use super::{
    BodyKind, Context, Endpoint, Format, Method, Operation, Response, Result, account,
    cookie_value, input, password,
};
use crate::{Error, auth::Session, spec::MethodStep, web::response};
use serde_json::json;

pub(in crate::web) fn register_methods(routes: &mut Vec<Endpoint>, html: bool) {
    for (step, name, path) in [
        (MethodStep::List, "methods", "/auth/methods/"),
        (
            MethodStep::SetPassword,
            "set_password",
            "/auth/password/set/",
        ),
        (MethodStep::IssueKey, "recovery_key", "/auth/recovery-key/"),
        (MethodStep::Recover, "recover", "/auth/recover/"),
    ] {
        let list = matches!(step, MethodStep::List);
        let method = if list { Method::GET } else { Method::POST };
        routes.push(Endpoint::new(
            name,
            method.clone(),
            format!("/api{path}"),
            Format::Api,
            if list {
                BodyKind::Empty
            } else {
                BodyKind::Json
            },
            Some(Operation::Methods(step)),
            move |ctx| handle(ctx, step),
        ));
        if html {
            routes.push(Endpoint::new(
                format!("page_{name}"),
                method,
                path,
                Format::Html,
                if list {
                    BodyKind::Empty
                } else {
                    BodyKind::Form
                },
                None,
                move |ctx| handle(ctx, step),
            ));
        }
    }
    if html {
        routes.push(Endpoint::new(
            "page_recover_form",
            Method::GET,
            "/auth/recover/",
            Format::Html,
            BodyKind::Empty,
            None,
            |ctx| async move {
                input::only(&ctx.query, &[])?;
                recover_page(&ctx, None)
            },
        ));
    }
}

fn recover_page(ctx: &Context, error: Option<&Error>) -> Result<Response> {
    let mut view = ctx.base();
    view["min_password"] = ctx.auth()?.config().minimum_password_chars().into();
    if let Some(error) = error {
        view["errors"] = response::fields(error, ctx.ko);
    }
    ctx.render("recover.html", view, error.map_or(200, Error::status))
}

/// The signup response is rendered for the *new* session. The anonymous
/// cookie and CSRF value have already been consumed when we arrive here.
pub(super) async fn page(
    ctx: &Context,
    session: &Session,
    key: Option<&str>,
    error: Option<&Error>,
    status: u16,
) -> Result<Response> {
    let auth = ctx.auth()?;
    let methods = auth.access(&ctx.state.origin, session).methods().await?;
    let mut view = ctx.base();
    view["user"] = json!(session.actor());
    view["csrf"] = session.csrf().into();
    view["min_password"] = auth.config().minimum_password_chars().into();
    view["email_login"] = auth.config().email_login().into();
    view["methods"] = json!(methods);
    for (index, provider) in methods.providers.iter().enumerate() {
        let slug = provider.slug;
        let row = &mut view["methods"]["providers"][index];
        row["start"] = ctx.url_for(&format!("page_{slug}_start"), &[])?.into();
        row["settings"] = ctx.url_for(&format!("page_{slug}"), &[])?.into();
    }
    if let Some(error) = error {
        view["errors"] = response::fields(error, ctx.ko);
    } else if let Some(value) = key {
        view["recovery_key"] = value.into();
    }
    ctx.render("methods.html", view, status)
}

async fn handle(ctx: Context, step: MethodStep) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    match apply(&ctx, step).await {
        Err(e @ Error::Validation(_)) if ctx.form => match step {
            MethodStep::Recover => recover_page(&ctx, Some(&e)),
            _ => page(&ctx, ctx.session()?, None, Some(&e), e.status()).await,
        },
        other => other,
    }
}

async fn apply(ctx: &Context, step: MethodStep) -> Result<Response> {
    let access = ctx.auth()?.access(&ctx.state.origin, ctx.session()?);
    let required = |name| input::required(&ctx.data, name);
    match step {
        MethodStep::List if ctx.form => return page(ctx, ctx.session()?, None, None, 200).await,
        MethodStep::List => return ctx.json(access.methods().await?),
        MethodStep::IssueKey => {
            input::only(&ctx.data, &["password"])?;
            let key = access.rotate_key(password(ctx)?).await?;
            if ctx.form {
                return page(ctx, ctx.session()?, Some(&key), None, 200).await;
            }
            return ctx.json(json!({"recovery_key":key}));
        }
        MethodStep::SetPassword => {
            input::only(&ctx.data, &["password", "password_confirm"])?;
            access
                .set_password(required("password")?, required("password_confirm")?)
                .await?;
        }
        MethodStep::Recover => {
            input::only(&ctx.data, &["recovery_key", "password", "password_confirm"])?;
            let changed = access
                .recover(
                    required("recovery_key")?,
                    required("password")?,
                    required("password_confirm")?,
                )
                .await?;
            return account::after_change(ctx, changed);
        }
    }
    let response = if ctx.form {
        account::login_page(ctx)?
    } else {
        Response::empty()
    };
    response.cookie(&cookie_value(None, ctx.state.secure))
}
