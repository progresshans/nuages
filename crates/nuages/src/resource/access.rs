//! Delegate only the four model checks of explicitly participating admins.
//! Account creation, staff promotion and delegation stay local operations.
use crate::{
    Application, Context, Error, Permission, Response, Result,
    auth::permission_manager,
    input,
    web::{BodyKind, Endpoint, Format},
};
use axum::http::Method;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) type Models = BTreeMap<&'static str, &'static str>;

pub(crate) fn install(endpoints: &mut Vec<Endpoint>, base: &str) {
    let path = format!("{base}permissions/");
    endpoints.push(Endpoint::new(
        "admin_permissions",
        Method::GET,
        path.clone(),
        Format::Html,
        BodyKind::Empty,
        None,
        edit,
    ));
    endpoints.push(Endpoint::new(
        "admin_permissions_save",
        Method::POST,
        path,
        Format::Html,
        BodyKind::Form,
        None,
        save,
    ));
}

impl Application {
    pub(crate) async fn manage_rights(&self, user: &str, model: &str, value: &str) -> Result<()> {
        let auth = self.auth()?;
        let account = auth.find_user(user).await?;
        if model == "--manager" {
            let enabled = match value {
                "on" => true,
                "off" => false,
                _ => return Err(Error::Invalid("choose on or off")),
            };
            return auth.set_permission_manager(account.id, enabled).await;
        }
        if !self.state.staff_models.contains_key(model) {
            return Err(Error::Invalid("unknown staff model"));
        }
        let mut grants = Vec::new();
        if value != "none" {
            for name in value.split(',') {
                let permission = Permission::ALL
                    .into_iter()
                    .find(|p| p.name() == name)
                    .ok_or(Error::Invalid("choose view,add,change,delete or none"))?;
                if grants.contains(&permission) {
                    return Err(Error::Invalid("duplicate permission"));
                }
                grants.push(permission);
            }
        }
        auth.assign_model(account.id, model, &grants, None).await
    }
}

async fn edit(ctx: Context) -> Result<Response> {
    if !permission_manager(ctx.require_user()?) {
        return Err(Error::Forbidden);
    }
    input::only(&ctx.query, &["user", "result"])?;
    let mut layout = ctx.base();
    layout["edit_rights"] = ctx.path.clone().into();
    if let Some(username) = ctx
        .query
        .get("user")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        let auth = ctx.auth()?;
        let account = auth.find_user(username).await?;
        let granted = auth.staff_grants(&ctx, account.id).await?;
        let rows=ctx.state.staff_models.iter().map(|(&model,&label)|{
            let options=Permission::ALL.map(|p|{
                let key=p.key(model);
                json!({"name":p.name(),"direct":granted.direct.contains(&key),"inherited":granted.inherited.contains(&key)})
            });
            json!({"model":model,"label":label,"previous":granted.selected(model),"options":options})
        }).collect::<Vec<_>>();
        if let Some(result) = ctx.query.get("result").and_then(Value::as_str) {
            let receipt = ctx
                .state
                .results(ctx.require_user()?, "@staff/permissions", result)?;
            if receipt["user"] == account.id {
                layout["saved"] = receipt["model"].clone();
            }
        }
        layout["target"] = account.username.into();
        layout["models"] = rows.into();
    }
    ctx.render("admin_permissions.html", layout, 200)
}

async fn save(ctx: Context) -> Result<Response> {
    if !permission_manager(ctx.require_user()?) {
        return Err(Error::Forbidden);
    }
    input::only(&ctx.query, &[])?;
    let fields = &ctx.data;
    input::only(
        fields,
        &[
            "user", "model", "previous", "view", "add", "change", "delete",
        ],
    )?;
    let model = input::required(fields, "model")?;
    if !ctx.state.staff_models.contains_key(model) {
        return Err(Error::Forbidden);
    }
    let previous = fields
        .get("previous")
        .and_then(Value::as_str)
        .ok_or(Error::Invalid("previous selection"))?;
    let mut grants = Vec::new();
    for p in Permission::ALL {
        if let Some(value) = fields.get(p.name()) {
            if value != "1" {
                return Err(Error::Invalid("permission selection"));
            }
            grants.push(p);
        }
    }
    let auth = ctx.auth()?;
    let username = input::required(fields, "user")?;
    let target = auth.find_user(username).await?;
    auth.assign_model(target.id, model, &grants, Some((&ctx, previous)))
        .await?;
    // A receipt is optional feedback. Losing it cannot undo or replay a save.
    let mut params = vec![("user", target.username.as_str())];
    if ctx
        .state
        .remember(
            ctx.require_user()?,
            "@staff/permissions",
            ctx.request_id(),
            json!({"user":target.id, "model":model}),
        )
        .is_ok()
    {
        params.push(("result", ctx.request_id()));
    }
    let query = crate::web::encode(params);
    Response::redirect(&format!("{}?{query}", ctx.path))
}
