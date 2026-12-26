//! Auth views disclose only fields the current step needs. Failed form posts
//! may redisplay public input, never a submitted key, password or old ticket.
use super::{Action, Context, Error, Kind, Response, Result, flow, input, view};
use crate::{auth::social::Pending, web::response};
use serde_json::{Value, json};

pub(super) async fn verify(ctx: Context, kind: Kind) -> Result<Response> {
    input::only(&ctx.query, &["token"])?;
    let token = input::required(&ctx.query, "token")?;
    flow(&ctx, kind)?.check_verification(token).await?;
    let mut data = view(&ctx, kind)?;
    data["verify_url"] = ctx
        .url_for(&format!("page_{}_verify", kind.slug()), &[])?
        .into();
    data["verification_token"] = token.into();
    ctx.render(kind.template(), data, 200)
}

async fn connection(ctx: &Context, kind: Kind, data: &mut Value) -> Result<()> {
    let methods = ctx
        .auth()?
        .access(&ctx.state.origin, ctx.session()?)
        .methods()
        .await?;
    let provider = methods
        .providers
        .iter()
        .find(|m| m.slug == kind.slug())
        .ok_or(Error::NotFound)?;
    data["linked"] = provider.linked.into();
    data["can_unlink"] = provider.can_unlink.into();
    data["passwordless"] = (!methods.has_password).into();
    data["recent"] = methods.recent.into();
    data["unlink"] = ctx
        .url_for(&format!("page_{}_unlink", kind.slug()), &[])?
        .into();
    Ok(())
}

pub(super) async fn settings(ctx: &Context, kind: Kind, error: Option<&Error>) -> Result<Response> {
    input::only(&ctx.query, &[])?;
    let mut data = view(ctx, kind)?;
    connection(ctx, kind, &mut data).await?;
    if let Some(e) = error {
        data["errors"] = response::fields(e, ctx.ko);
    }
    ctx.render(kind.template(), data, error.map_or(200, Error::status))
}

pub(super) async fn retry(ctx: &Context, kind: Kind, error: Error) -> Result<Response> {
    let Some(ticket) = ctx.data.get("ticket").and_then(Value::as_str) else {
        return Err(error);
    };
    let Ok(current) = flow(ctx, kind)?.pending().await else {
        return Err(error);
    };
    if ticket != current.ticket
        || !matches!(
            current.action,
            Action::Email | Action::Signup | Action::Link
        )
    {
        return Err(error);
    }
    confirmation(ctx, kind, current, Some(&error)).await
}

pub(super) async fn confirmation(
    ctx: &Context,
    kind: Kind,
    pending: Pending,
    error: Option<&Error>,
) -> Result<Response> {
    let mut data = view(ctx, kind)?;
    data["confirm"] = ctx
        .url_for(&format!("page_{}_confirm", kind.slug()), &[])?
        .into();
    let mut values = json!({});
    match pending.action {
        Action::Signup => {
            let form = ctx.auth()?.config().social_form().ok_or(Error::NotFound)?;
            data["fields"] = Value::Array(form.widgets(None).collect());
            if error.is_some() {
                for item in &form.fields {
                    let key = item.field.name;
                    if item.field.readable
                        && let Some(value) = ctx.data.get(key)
                    {
                        values[key] = value.clone();
                    }
                }
                values["username"] = json!(ctx.data.get("username").and_then(Value::as_str));
            }
        }
        Action::Email if error.is_some() => {
            values["email"] = json!(ctx.data.get("email").and_then(Value::as_str));
        }
        Action::Link => connection(ctx, kind, &mut data).await?,
        _ => {}
    }
    data["values"] = values;
    data["pending"] = if matches!(pending.action, Action::Connect) && ctx.actor().is_none() {
        data["confirm"] = Value::Null;
        json!({"action":"connect"})
    } else {
        json!(pending)
    };
    data["errors"] = match error {
        Some(Error::Duplicate) => response::fields(&Error::field("username", "duplicate"), ctx.ko),
        Some(err) => response::fields(err, ctx.ko),
        None => json!([]),
    };
    ctx.render(kind.template(), data, error.map_or(200, Error::status))
}
