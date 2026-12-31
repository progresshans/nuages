//! Delegate only the four model checks of explicitly participating admins.
//! Account creation, staff promotion and delegation stay local operations.
use super::{Actor, Model, Policy, Resource};
use crate::{
    Application, Context, Error, Permission, Response, Result,
    auth::permission_manager,
    input,
    web::{BodyKind, Endpoint, Format},
};
use axum::http::Method;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

// Grants are per model. Two editors of that model can differ in which
// operations they offer, so never let registration order pick a winner.
pub(crate) type Models = BTreeMap<&'static str, Vec<Arc<dyn Editor>>>;

pub(crate) trait Editor: Send + Sync {
    fn summary(&self, actor: &Actor) -> Summary;
}

#[derive(serde::Serialize)]
pub(crate) struct Summary {
    label: &'static str,
    resource: &'static str,
    read_only: bool,
    available: Vec<&'static str>,
    missing: BTreeSet<String>,
}

// Same model-level summary as the staff home. A particular row or a
// custom action can still have extra checks at execution time.
pub(super) fn available<M: Model>(actor: &Actor, manages: bool, add: bool) -> Vec<&'static str> {
    Permission::ALL
        .into_iter()
        .filter(|&grant| {
            actor.can_model::<M>(grant)
                && match grant {
                    Permission::View => true,
                    Permission::Add => add,
                    Permission::Change | Permission::Delete => manages,
                }
        })
        .map(Permission::name)
        .collect()
}

impl<M: Policy<Site>, Site: 'static> Editor for Resource<M, Site> {
    fn summary(&self, actor: &Actor) -> Summary {
        let mut missing = BTreeSet::new();
        if !actor.can_model::<M>(Permission::View) {
            missing.insert(Permission::View.for_model::<M>());
        }
        for reference in self.references() {
            if !(reference.allowed)(actor) {
                missing.insert(Permission::View.key(reference.target_name));
            }
        }
        let available = if self.admin_allows(Some(actor)) {
            let manages = self.manages(Some(actor));
            available::<M>(actor, manages, manages && self.can_create(Some(actor)))
        } else {
            Vec::new()
        };
        Summary {
            label: self
                .admin
                .as_ref()
                .and_then(|admin| admin.label)
                .unwrap_or(M::NAME),
            resource: self.name,
            read_only: !self.admin_writable(),
            available,
            missing,
        }
    }
}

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
    pub(crate) async fn manage_rights(
        &self,
        user: &str,
        model: &str,
        grants: &[Permission],
    ) -> Result<()> {
        let auth = self.auth()?;
        let account = auth.find_user(user).await?;
        if !self.state.staff_models.contains_key(model) {
            return Err(Error::Invalid("unknown staff model"));
        }
        auth.assign_model(account.id, model, grants, None).await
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
        let (target, granted) = auth.staff_grants(&ctx, account.id).await?;
        let rows = ctx
            .state
            .staff_models
            .iter()
            .map(|(&model, editors)| {
                let options = Permission::ALL.map(|p| {
                    let key = p.key(model);
                    json!({
                        "name": p.name(),
                        "direct": granted.direct.contains(&key),
                        "inherited": granted.inherited.contains(&key),
                    })
                });
                let summaries = editors
                    .iter()
                    .map(|editor| editor.summary(&target))
                    .collect::<Vec<_>>();
                let label = if let [single] = summaries.as_slice() {
                    single.label
                } else {
                    model
                };
                json!({
                    "model": model, "label": label, "previous": granted.selected(model),
                    "options": options, "editors": summaries,
                })
            })
            .collect::<Vec<_>>();
        if let Some(result) = ctx.query.get("result").and_then(Value::as_str) {
            let receipt = ctx
                .state
                .results(ctx.require_user()?, "@staff/permissions", result)?;
            if receipt["user"] == account.id {
                layout["saved"] = receipt["model"].clone();
            }
        }
        layout["target"] = target.username.into();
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
