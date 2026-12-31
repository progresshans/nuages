use std::{collections::BTreeSet, sync::Arc};

use axum::http::Method;
use serde_json::{Value, json};

use super::responses::Operation as Output;
use super::{
    Action, Policy, Resource, actions::Batch, admin_page::ListPage, command::Mutation,
    listing::Inputs, organization::Read,
};
use crate::{
    Error, Result,
    app::Registry,
    data::{Kind, ObjectId, RecordKey},
    input,
    route::PathKind,
    spec::Operation,
    web::{BodyKind, Context, Endpoint, Format, Response, response},
};

#[derive(Clone, Copy)]
enum View {
    List(Option<ListPage>),
    ListEdit,
    Detail,
    AdminDetail,
    History,
    New,
    Edit,
    Create,
    Update,
    Delete,
    Transition(Action),
    Bulk(Batch),
    StaffAction(usize),
    #[cfg(feature = "images")]
    Cover(super::covers::Route),
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn prefix(&self) -> &'static str {
        self.name.rsplit('.').next().unwrap_or(self.name)
    }

    pub(super) fn namespace(&self) -> Option<&'static str> {
        self.name.rsplit_once('.').map(|(namespace, _)| namespace)
    }

    pub(super) fn register_routes(self: &Arc<Self>, registry: &mut Registry) -> Result<()> {
        use BodyKind::{Empty, Form, Json, Selection};
        use Method as H;
        use View as V;
        let key_kind = match M::KEY_KIND {
            Kind::Key => PathKind::Key,
            Kind::UuidKey => PathKind::Uuid,
            _ => {
                return Err(Error::Schema(format!(
                    "invalid primary key for {}",
                    M::NAME
                )));
            }
        };
        #[cfg(feature = "files")]
        self.register_files(registry, key_kind)?;
        let organization = self.organization_kind();
        let attach = |base: &str, format: Format, admin: bool| {
            let base = base.to_owned();
            move |method: Method,
                  path: &str,
                  name: &str,
                  body: BodyKind,
                  spec: Option<Operation>,
                  view: View| {
                let resource = self.clone();
                let group = if admin {
                    "admin_"
                } else if format == Format::Html {
                    "page_"
                } else {
                    ""
                };
                let name = format!("{group}{}_{name}", self.prefix());
                let mut endpoint = Endpoint::new(
                    name,
                    method,
                    format!("{base}{path}"),
                    format,
                    body,
                    spec,
                    move |ctx| {
                        let resource = resource.clone();
                        async move { resource.handle(ctx, view, admin).await }
                    },
                )
                .for_resource(key_kind, organization);
                if body == Form && matches!(view, V::Create | V::Update) {
                    if let Some(form) = self.rules.inputs(matches!(view, V::Create)) {
                        endpoint.repeated.include("", form);
                    }
                    for group in self.inlines(admin) {
                        group.repeated(&mut endpoint.repeated);
                    }
                }
                if matches!(view, V::List(_) | V::ListEdit)
                    || matches!(view, V::StaffAction(_)) && body == Selection
                {
                    let resource = self.clone();
                    endpoint.list_query = Some(Arc::new(move |values| {
                        resource.check_list_link(values, admin)
                    }));
                }
                endpoint
            }
        };
        if let Some(base) = &self.api {
            let route = attach(base, Format::Api, false);
            let fields = self.description();
            let spec = Operation::List {
                fields: self.responses.describe(fields.clone(), Output::List),
                parameters: self.list_parameters(),
            };
            registry.endpoints.extend([
                route(H::GET, "", "list", Empty, Some(spec), V::List(None)),
                route(
                    H::GET,
                    "{id}/",
                    "detail",
                    Empty,
                    Some(Operation::Detail(
                        self.responses.describe(fields.clone(), Output::Detail),
                    )),
                    V::Detail,
                ),
            ]);
            if !self.read_only {
                // OpenAPI is public. Do not publish defaults that the
                // anonymous field policy would withhold.
                let hidden = if M::FIELDS.iter().any(|f| f.literal_default.is_some()) {
                    Self::access(None, None).hidden
                } else {
                    Default::default()
                };
                registry.endpoints.extend([
                    route(
                        H::POST,
                        "",
                        "create",
                        Json,
                        Some(Operation::Create(
                            self.responses.describe(fields.clone(), Output::Create),
                            hidden,
                        )),
                        V::Create,
                    ),
                    route(
                        H::PATCH,
                        "{id}/",
                        "update",
                        Json,
                        Some(Operation::Update(
                            self.responses.describe(fields.clone(), Output::Update),
                        )),
                        V::Update,
                    ),
                    route(
                        H::DELETE,
                        "{id}/",
                        "delete",
                        Empty,
                        Some(Operation::Delete(fields.clone())),
                        V::Delete,
                    ),
                ]);
                for op in &self.transitions {
                    let path = format!("{{id}}/{}/", op.slug);
                    registry.endpoints.push(route(
                        H::POST,
                        &path,
                        op.slug,
                        Json,
                        Some(Operation::Action(
                            self.responses.describe(fields.clone(), Output::Detail),
                        )),
                        V::Transition(op.action),
                    ));
                }
            }
        }
        if let Some(base) = &self.pages {
            let route = attach(base, Format::Html, false);
            registry.endpoints.extend([
                route(H::GET, "", "list", Empty, None, V::List(None)),
                route(H::GET, "{id}/", "detail", Empty, None, V::Detail),
            ]);
            if !self.read_only {
                registry.endpoints.extend([
                    route(H::GET, "new/", "new", Empty, None, V::New),
                    route(H::POST, "new/", "create", Form, None, V::Create),
                    route(H::GET, "{id}/edit/", "edit", Empty, None, V::Edit),
                    route(H::POST, "{id}/edit/", "update", Form, None, V::Update),
                    route(H::POST, "{id}/delete/", "delete", Form, None, V::Delete),
                ]);
            }
        }
        if let Some(admin) = &self.admin {
            let route = attach(&admin.base, Format::Html, true);
            registry.endpoints.extend([
                route(H::GET, "", "list", Empty, None, V::List(None)),
                route(H::GET, "{id}/", "detail", Empty, None, V::AdminDetail),
            ]);
            for (slug, page) in self.admin_pages.iter().filter_map(|page| page.listing()) {
                registry.endpoints.push(route(
                    H::GET,
                    &format!("pages/{slug}/"),
                    &format!("page_{slug}"),
                    Empty,
                    None,
                    V::List(Some(page)),
                ));
            }
            if admin.history {
                registry.endpoints.push(route(
                    H::GET,
                    "{id}/history/",
                    "history",
                    Empty,
                    None,
                    V::History,
                ));
            }
            if self.admin_writable() {
                if !admin.list_edit.is_empty() {
                    registry.endpoints.extend([
                        route(H::GET, "edit-list/", "list_edit", Empty, None, V::ListEdit),
                        route(
                            H::POST,
                            "edit-list/",
                            "list_update",
                            Selection,
                            None,
                            V::ListEdit,
                        ),
                    ]);
                }
                registry.endpoints.extend([
                    route(H::GET, "add/", "add", Empty, None, V::New),
                    route(H::POST, "add/", "create", Form, None, V::Create),
                    route(H::GET, "{id}/change/", "edit", Empty, None, V::Edit),
                    route(H::POST, "{id}/change/", "update", Form, None, V::Update),
                    route(H::POST, "{id}/delete/", "delete", Form, None, V::Delete),
                ]);
            }
            for (index, cb) in admin.callbacks.iter().enumerate() {
                if cb.list {
                    registry.endpoints.push(route(
                        H::POST,
                        &format!("actions/{}/", cb.slug),
                        &cb.route(false),
                        Selection,
                        None,
                        V::StaffAction(index),
                    ));
                }
                if cb.detail {
                    registry.endpoints.push(route(
                        H::POST,
                        &format!("{{id}}/actions/{}/", cb.slug),
                        &cb.route(true),
                        Form,
                        None,
                        V::StaffAction(index),
                    ));
                }
            }
            for &action in &admin.actions {
                let op = self.operation(action)?;
                registry.endpoints.push(route(
                    H::POST,
                    &format!("{{id}}/{}/", op.slug),
                    &admin.route(false, op),
                    Form,
                    None,
                    V::Transition(action),
                ));
            }
            for &mode in &admin.bulk {
                let op = self.operation(mode.action)?;
                registry.endpoints.push(route(
                    H::POST,
                    &format!("{}-selected/", op.slug),
                    &admin.route(true, op),
                    Selection,
                    None,
                    V::Bulk(mode),
                ));
            }
        }
        #[cfg(feature = "images")]
        if let Some(options) = &self.image {
            for admin in [false, true] {
                for (name, path, method, format, body, spec, handler) in
                    self.cover_routes(options, admin)
                {
                    let route = attach("", format, admin);
                    registry.endpoints.push(route(
                        method,
                        &path,
                        name,
                        body,
                        spec,
                        View::Cover(handler),
                    ));
                }
            }
        }
        Ok(())
    }

    async fn handle(&self, mut ctx: Context, view: View, admin: bool) -> Result<Response> {
        if admin && self.organization.is_none() && !self.admin_allows(ctx.actor()) {
            return if ctx.actor().is_none() {
                Err(Error::LoginRequired)
            } else {
                Err(Error::Forbidden)
            };
        }
        let lookup = ctx.form
            && matches!(view, View::New | View::Edit | View::Create | View::Update)
            && self.has_pickers()
            && ctx.query.contains_key("pick");
        let deleting = matches!(view, View::Delete) && !ctx.form;
        if lookup {
            if ctx.read_only {
                input::only(&ctx.query, &["pick", "q", "page"])?;
            } else {
                input::only(&ctx.query, &["pick", "page"])?;
            }
        } else if admin && matches!(view, View::Edit) && ctx.query.contains_key("inline") {
            input::only(&ctx.query, &["inline", "page"])?;
            ctx.page()?;
            if !self
                .inlines(true)
                .any(|group| group.parent_paging() && ctx.query["inline"] == group.name())
            {
                return Err(Error::Invalid("inline page"));
            }
        } else if deleting {
            input::only(
                &ctx.query,
                Self::revision().map(|f| self.rules.name(f)).as_slice(),
            )?;
        } else if matches!(view, View::History) {
            input::only(&ctx.query, &["page"])?;
        } else if !matches!(view, View::List(_) | View::ListEdit | View::StaffAction(_))
            && !ctx.query.is_empty()
        {
            #[cfg(feature = "images")]
            if matches!(view, View::Cover(super::covers::Route::Detach)) && !ctx.form {
                input::only(&ctx.query, &["version"])?;
            } else {
                return Err(Error::Invalid("unexpected query"));
            }
            #[cfg(not(feature = "images"))]
            return Err(Error::Invalid("unexpected query"));
        }
        let id = if ctx.params.contains_key("id") {
            Some(ctx.key::<M>()?)
        } else {
            None
        };
        if lookup {
            // A search submission redisplays a draft, never a mutation.
            return self.form(&mut ctx, id, admin, None).await;
        }
        match view {
            View::List(screen) => self.list(&mut ctx, admin, screen).await,
            View::ListEdit => self.edit_list(&mut ctx).await,
            View::StaffAction(index) => self.run_action(&mut ctx, index, id).await,
            View::History => self.history(&mut ctx, id.ok_or(Error::NotFound)?).await,
            View::AdminDetail => {
                self.admin_detail(&mut ctx, id.ok_or(Error::NotFound)?)
                    .await
            }
            View::Detail => self.detail(&mut ctx, id.ok_or(Error::NotFound)?).await,
            View::New | View::Edit => self.form(&mut ctx, id, admin, None).await,
            View::Bulk(batch) => {
                // Check before rendering results. Each submitted change will
                // check again under its own lock before touching the object.
                drop(self.member_snapshot(&mut ctx, true).await?);
                if !self.manages(ctx.actor()) {
                    return Err(Error::Forbidden);
                }
                self.bulk(&ctx, batch).await
            }
            #[cfg(feature = "images")]
            View::Cover(route) => {
                self.cover_command(ctx, route, id.ok_or(Error::NotFound)?, admin)
                    .await
            }
            _ => {
                let mutation = match view {
                    View::Create => Mutation::Create(&ctx.data),
                    View::Update => Mutation::Edit(&ctx.data),
                    View::Delete => Mutation::Delete,
                    View::Transition(action) => Mutation::Transition(action, &ctx.data),
                    _ => return Err(Error::Method),
                };
                let editing = matches!(view, View::Create | View::Update);
                let outcome = if editing && self.inlines(admin).next().is_some() {
                    self.submit_inlines(&ctx, id, admin).await
                } else {
                    self.change(&ctx, id, mutation, admin)
                        .await
                        .map_err(super::inline::Issue::from)
                };
                match outcome {
                    Err(issue)
                        if editing
                            && ctx.form
                            && ((issue.row.is_some()
                                && matches!(issue.error, Error::NotFound))
                                || matches!(
                                    issue.error,
                                    Error::Validation(_)
                                        | Error::StaleVersion
                                        | Error::Duplicate
                                        | Error::Constraint
                                )) =>
                    {
                        self.form(&mut ctx, id, admin, Some(&issue)).await
                    }
                    Err(issue) => Err(issue.into_error()),
                    Ok(change) if ctx.form => {
                        let url = if admin {
                            self.link(&ctx, "admin", "list", None)?
                        } else if change.data.is_null() {
                            self.link(&ctx, "page", "list", None)?
                        } else {
                            self.link(&ctx, "page", "detail", Some(change.id))?
                        };
                        Response::redirect(&url)
                    }
                    Ok(change) if change.data.is_null() => Ok(Response::empty()),
                    Ok(change) => Response::json(
                        if matches!(view, View::Create) {
                            201
                        } else {
                            200
                        },
                        change.data,
                    ),
                }
            }
        }
    }

    pub(super) fn link(
        &self,
        ctx: &Context,
        area: &str,
        view: &str,
        id: Option<ObjectId>,
    ) -> Result<String> {
        let name = format!("{area}_{}_{view}", self.prefix());
        match id {
            Some(id) => self.resource_url(ctx, &name, &[("id", &id.to_string())]),
            None => self.resource_url(ctx, &name, &[]),
        }
    }

    pub(super) fn resource_url(
        &self,
        ctx: &Context,
        name: &str,
        args: &[(&str, &str)],
    ) -> Result<String> {
        // Never rely on a shorthand. A second mount can own the same suffix.
        let qualified = self.namespace().map(|ns| format!("{ns}.{name}"));
        let name = qualified.as_deref().unwrap_or(name);
        if self.organization_kind().is_none() {
            return ctx.url_for(name, args);
        }
        let mut params = Vec::with_capacity(args.len() + 1);
        params.push(("org", ctx.param("org")?));
        params.extend_from_slice(args);
        ctx.url_for(name, &params)
    }

    pub(super) fn columns(
        &self,
        actor: Option<&crate::auth::Actor>,
        admin: bool,
    ) -> Vec<&'static crate::data::Field> {
        let public = M::fields(actor);
        let declared = self
            .admin
            .as_ref()
            .filter(|a| admin && !a.columns.is_empty());
        let columns = declared
            .map(|a| a.columns.clone())
            .unwrap_or_else(|| M::FIELDS.iter().collect());
        columns
            .into_iter()
            .filter(|f| {
                self.readable(f)
                    && public.permits(f)
                    && !self.references().iter().any(|r| r.path.via.name == f.name)
            })
            .collect()
    }

    pub(super) fn layout(&self, ctx: &Context) -> Result<Value> {
        let mut layout = ctx.base();
        self.present_actions(&mut layout, ctx.actor());
        layout["resource_name"] = self.name.into();
        let urls = &mut layout["urls"];
        if self.pages.is_some() {
            urls["list"] = self.link(ctx, "page", "list", None)?.into();
            if self.can_create(ctx.actor()) {
                urls["new"] = self.link(ctx, "page", "new", None)?.into();
            }
        }
        if self.admin_allows(ctx.actor()) {
            urls["admin"] = self.link(ctx, "admin", "list", None)?.into();
            if self.manages(ctx.actor()) && self.can_create(ctx.actor()) {
                urls["add"] = self.link(ctx, "admin", "add", None)?.into();
            }
        }
        Ok(layout)
    }

    fn present_row(
        &self,
        ctx: &Context,
        item: &super::read::Visible<M>,
        admin: bool,
        selected: &[&crate::data::Field],
    ) -> Result<Value> {
        let model = &item.row;
        // Only the projection supplies record fields. Keep them nested even
        // when their names collide with server-generated links or actions.
        let record = item.html(self, admin.then_some(selected));
        let mut out = self.row_controls(ctx, item, admin)?;
        if admin {
            self.callback_checkbox(ctx, item, &mut out)?;
        }
        if let Some(title) = self.presentation.caption(&record, admin, &self.rules) {
            out["caption"] = title;
        } else {
            // A wire string can be a key, date or document. Use only
            // readable text for the caption, then skip just that one field.
            let caption = selected
                .iter()
                .find(|f| {
                    !admin
                        && f.kind == Kind::Text
                        && record
                            .get(self.rules.name(f))
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty())
                })
                .map_or("id", |f| self.rules.name(f));
            let mut fields = selected
                .iter()
                .filter_map(|f| {
                    record.get(self.rules.name(f)).map(|v| {
                        let mut field =
                            json!({"name":self.rules.name(f),"label":self.rules.label(f)});
                        field["value"] = if self.is_nested(f) {
                            super::nested::display(v)
                        } else {
                            super::html_value(f, v.clone())
                        };
                        if !admin && self.rules.name(f) == caption {
                            field["heading"] = true.into();
                        }
                        field
                    })
                })
                .collect::<Vec<_>>();
            if admin {
                let config = self.admin.as_ref().ok_or(Error::Internal)?;
                fields.extend(config.computed_fields(&self.rules, &record, model));
                fields.extend(self.references().iter().map(|r| {
                    let via = r.path.via;
                    json!({"name":via.name, "label":via.label, "value":item.nested.get(via.name)})
                }));
            } else {
                fields.extend(self.rules.computed_texts().filter_map(|(name, label)| {
                    record
                        .get(name)
                        .map(|value| json!({"name":name,"label":label,"value":value}))
                }));
                out["caption"] = if caption == "id" {
                    json!(format!("#{}", model.id()))
                } else {
                    record[caption].clone()
                };
            }
            out["fields"] = fields.into();
        }
        out["record"] = record;
        Ok(out)
    }

    fn row_controls(
        &self,
        ctx: &Context,
        item: &super::read::Visible<M>,
        admin: bool,
    ) -> Result<Value> {
        let model = &item.row;
        let id = Some(model.id().object_id());
        let mut out = json!({"links":{}, "media":{}, "actions":[], "fields":[]});
        if admin {
            out["key"] = json!(model.id());
        }
        if let Some(f) = Self::revision()
            && self.includes(f)
            && item.access.permits(f)
        {
            out["revision"] = json!(model.revision());
        }
        if admin {
            out["links"]["detail"] = self.link(ctx, "admin", "detail", id)?.into();
            if self.admin.as_ref().is_some_and(|a| a.history)
                && ctx
                    .actor()
                    .is_some_and(|actor| model.can_view_history(actor))
            {
                out["links"]["history"] = self.link(ctx, "admin", "history", id)?.into();
            }
            if !self.manages(ctx.actor()) {
                return Ok(out);
            }
        } else if self.pages.is_some() {
            out["links"]["detail"] = self.link(ctx, "page", "detail", id)?.into();
        }
        let Some(actor) = ctx.actor().filter(|_| !self.read_only) else {
            return Ok(out);
        };
        if model.allows(actor, Action::Edit) {
            out["links"]["edit"] = self
                .link(ctx, if admin { "admin" } else { "page" }, "edit", id)?
                .into();
            if self.has_cover()
                && (admin || self.pages.is_some())
                && self.visible_identity(&item.access)
            {
                let area = if admin { "admin" } else { "page" };
                out["links"]["cover"] = self.link(ctx, area, "cover", id)?.into();
                out["links"]["cover_delete"] = self.link(ctx, area, "cover_delete", id)?.into();
            }
        }
        if (admin || self.pages.is_some()) && model.allows(actor, Action::Delete) {
            out["links"]["delete"] = self
                .link(ctx, if admin { "admin" } else { "page" }, "delete", id)?
                .into();
        }
        self.action_controls(ctx, model, &mut out)?;
        Ok(out)
    }

    async fn present_detail(
        &self,
        ctx: &Context,
        db: &mut crate::db::Conn,
        item: &super::read::Visible<M>,
        admin: bool,
        layout: &mut Value,
    ) -> Result<()> {
        let Value::Object(row) =
            self.present_row(ctx, item, admin, &self.columns(ctx.actor(), admin))?
        else {
            return Err(Error::Internal);
        };
        layout.as_object_mut().ok_or(Error::Internal)?.extend(row);
        if admin {
            self.callback_buttons(ctx, item, layout)?;
        }
        #[cfg(feature = "images")]
        if self.has_cover()
            && self.visible_identity(&item.access)
            && let Some(file) = self
                .media(ctx)?
                .current(&mut *db, M::TABLE, item.row.id().object_id())
                .await?
        {
            layout["media"]["cover"] = self.cover_metadata(
                ctx,
                item.row.id().object_id(),
                &file,
                item.row.revision().ok_or(Error::Internal)?,
                admin,
            )?;
        }
        #[cfg(feature = "files")]
        if admin && !self.attachments.is_empty() && self.visible_identity(&item.access) {
            layout["attachments"] = self.file_controls(ctx, db, &item.row, true).await?;
        }
        #[cfg(not(any(feature = "images", feature = "files")))]
        let _ = db;
        Ok(())
    }

    async fn history(&self, ctx: &mut Context, id: M::Id) -> Result<Response> {
        let page = ctx.page()?;
        let mut tx = self
            .member_snapshot(ctx, true)
            .await?
            .ok_or(Error::Forbidden)?;
        let actor = ctx.require_user()?;
        let db = tx.connection_mut();
        let row = self.key_query(Some(actor))?.get_on(db, id).await?;
        if !row.can_view_history(actor) {
            return Err(Error::Forbidden);
        }
        let scope = ctx.state.audit_scope(tx.organization());
        let track = scope != crate::AuditScope::Legacy;
        let history = crate::effects::history_on(
            tx.connection_mut(),
            self.name,
            id.object_id(),
            track,
            Some(crate::effects::HistoryPage {
                include_names: self.admin.as_ref().is_some_and(|a| a.history_names),
                scope,
                number: page,
                size: self.list_size(true),
            }),
            Some(ctx.auth()?),
        )
        .await?;
        let more = history.entries.len() > self.list_size(true) as usize;
        let fields = Self::access(Some(actor), Some(&row));
        let columns = self.columns(Some(actor), true);
        let mut items = Vec::new();
        for (index, event) in history
            .entries
            .into_iter()
            .take(self.list_size(true) as usize)
            .enumerate()
        {
            let username = history.names.get(index).and_then(Option::as_deref);
            let visible = event
                .fields
                .iter()
                .filter_map(|name| columns.iter().find(|f| f.name == name && fields.permits(f)))
                .collect::<Vec<_>>();
            let changes = visible
                .iter()
                .map(|f| self.rules.name(f))
                .collect::<Vec<_>>();
            let labels = visible
                .iter()
                .map(|f| json!({"name":self.rules.name(f), "label":self.rules.label(f)}))
                .collect::<Vec<_>>();
            let time =
                jiff::Timestamp::from_second(event.created_at).map_err(|_| Error::Storage)?;
            let operation = self
                .transitions
                .iter()
                .find(|op| op.action.name() == event.action)
                .map(|op| self.action_label(op));
            items.push(json!({
                "time":time.to_string(), "when":time.strftime("%F %T UTC").to_string(),
                "action":event.action, "operation":operation,
                "actor":event.actor_id, "username":username,
                "fields":changes, "labels":labels, "version":event.version, "request_id":event.request_id,
            }));
        }
        tx.rollback().await?;
        let mut layout = self.layout(ctx)?;
        layout["links"]["detail"] = self
            .link(ctx, "admin", "detail", Some(id.object_id()))?
            .into();
        layout["object_id"] = id.object_id().to_string().into();
        layout["model_label"] = self
            .admin
            .as_ref()
            .and_then(|a| a.label)
            .unwrap_or(self.prefix())
            .into();
        layout["events"] = items.into();
        layout["page"] = page.into();
        if page > 1 {
            layout["prev_url"] = format!("{}?page={}", ctx.path, page - 1).into();
        }
        if more && let Some(next) = page.checked_add(1) {
            layout["next_url"] = format!("{}?page={next}", ctx.path).into();
        }
        ctx.render("admin_history.html", layout, 200)
    }

    async fn admin_detail(&self, ctx: &mut Context, id: M::Id) -> Result<Response> {
        let cfg = self.admin.as_ref().ok_or(Error::NotFound)?;
        let member = self.member_snapshot(ctx, true).await?;
        let mut read = Read::open(ctx, member).await?;
        let db = read.connection();
        let mut row = self.one(db, ctx.actor(), id).await?;
        self.related_labels(db, ctx.actor(), std::slice::from_mut(&mut row))
            .await?;
        let mut layout = self.layout(ctx)?;
        self.present_detail(ctx, db, &row, true, &mut layout)
            .await?;
        drop(read);
        ctx.render(cfg.detail, layout, 200)
    }

    async fn detail(&self, ctx: &mut Context, id: M::Id) -> Result<Response> {
        #[cfg(feature = "files")]
        let with_files = ctx.form && !self.attachments.is_empty();
        #[cfg(not(feature = "files"))]
        let with_files = false;
        let member = if with_files && ctx.actor().is_some() {
            Some(self.actor_snapshot(ctx, false).await?)
        } else if with_files && self.organization.is_none() {
            Some(
                ctx.state
                    .transaction_for(crate::db::TxMode::Snapshot, None)
                    .await?,
            )
        } else {
            self.member_snapshot(ctx, false).await?
        };
        let mut read = Read::open(ctx, member).await?;
        let db = read.connection();
        if !ctx.form {
            let actor = ctx.actor();
            let value = self
                .projected_get(
                    db,
                    actor,
                    &self.key_query(actor)?,
                    &Inputs::default(),
                    id,
                    self.responses.columns(Output::Detail),
                )
                .await?;
            return ctx.json(value);
        }
        let row = self.one(db, ctx.actor(), id).await?;
        let mut layout = self.layout(ctx)?;
        self.present_detail(ctx, db, &row, false, &mut layout)
            .await?;
        #[cfg(feature = "files")]
        if with_files && self.visible_identity(&row.access) {
            layout["attachments"] = self.file_controls(ctx, db, &row.row, false).await?;
        }
        drop(read);
        ctx.render(self.detail, layout, 200)
    }

    async fn list(
        &self,
        ctx: &mut Context,
        admin: bool,
        screen: Option<ListPage>,
    ) -> Result<Response> {
        let mut snapshot = self.member_snapshot(ctx, admin).await?;
        if let Some(page) = screen
            && !(page.permit)(ctx.require_user()?)
        {
            return Err(Error::Forbidden);
        }
        let (query, inputs) = self.filtered(ctx, admin)?;
        let page = ctx.page()?;
        let window = crate::data::ListWindow::page(page, self.list_size(admin))?;
        // Additional windows and related reads must observe one snapshot.
        let columns = if ctx.form {
            None
        } else {
            self.responses.columns(Output::List)
        };
        let expands = self.expands(columns) || (ctx.form && self.has_cover());
        if snapshot.is_none() && (inputs.row_rule::<M, Site>().is_some() || expands) {
            snapshot = Some(
                ctx.state
                    .transaction_for(crate::db::TxMode::Snapshot, None)
                    .await?,
            );
        }
        let mut read = Read::open(ctx, snapshot).await?;
        let db = read.connection();
        if !ctx.form {
            let value = self
                .projected_page(db, ctx.actor(), &query, &inputs, window, columns)
                .await?;
            return ctx.json(value.into_json());
        }
        let mut rows = self
            .listed(db, ctx.actor(), &query, &inputs, window, None)
            .await?;
        if admin {
            self.related_labels(db, ctx.actor(), &mut rows.items)
                .await?;
        }
        let mut layout = self.layout(ctx)?;
        #[cfg(feature = "images")]
        let covers = if self.has_cover() {
            let ids = rows
                .items
                .iter()
                .filter(|item| self.visible_identity(&item.access))
                .map(|i| i.row.id().object_id())
                .collect::<Vec<_>>();
            self.media(ctx)?.current_many(db, M::TABLE, &ids).await?
        } else {
            Default::default()
        };
        let columns = self.columns(ctx.actor(), admin);
        let mut headers = columns
            .iter()
            .map(|f| json!({"name":self.rules.name(f),"label":self.rules.label(f)}))
            .collect::<Vec<_>>();
        if admin {
            let config = self.admin.as_ref().ok_or(Error::Internal)?;
            headers.extend(config.computed_headers(&self.rules, &columns));
            headers.extend(self.references().iter().map(|r| {
                let via = r.path.via;
                json!({"name":via.name,"label":via.label})
            }));
        }
        layout["columns"] = headers.into();
        let flag = self.present_listing(ctx, admin, &mut layout);
        if admin {
            self.batch_controls(ctx, &rows.items, &mut layout)?;
            self.callback_menu(ctx, &rows.items, &mut layout)?;
        }
        if admin
            && let Some(actor) = ctx.actor()
            && rows
                .items
                .iter()
                .any(|item| self.list_editable(actor, Some(&item.row), &item.access))
        {
            layout["urls"]["list_edit"] = self.listing_link(ctx, "list_edit")?.into();
        }
        let mut records = Vec::with_capacity(rows.items.len());
        for item in rows.items {
            let mut row = self.present_row(ctx, &item, admin, &columns)?;
            #[cfg(feature = "images")]
            if let Some(file) = covers.get(&item.row.id().object_id()) {
                row["media"]["cover"] = self.cover_metadata(
                    ctx,
                    item.row.id().object_id(),
                    file,
                    item.row.revision().ok_or(Error::Internal)?,
                    admin,
                )?;
            }
            if admin && self.has_pickers() {
                row["links"]["pickers"] =
                    self.picker_links(row["links"]["edit"].as_str(), &item.access, false);
            }
            records.push(row);
        }
        layout["records"] = records.into();
        layout["page"] = page.into();
        if admin && let Some(flag) = flag {
            self.present_summary(&mut layout, ctx, flag, db).await?;
        }
        let template = if admin {
            let config = self.admin.as_ref().ok_or(Error::Internal)?;
            if let Some(label) = screen.map(|page| page.label).or(config.label) {
                layout["heading"] = label.into();
            }
            layout["urls"]["listing"] = ctx.path.clone().into();
            if self.has_pickers() {
                layout["urls"]["pickers"] = self.picker_links(
                    layout["urls"]["add"].as_str(),
                    &Self::access(ctx.actor(), None),
                    true,
                );
            }
            let mut links = self.admin_links(ctx)?;
            if let Read::Snapshot(tx) = &mut read {
                for group in self.inlines(admin) {
                    if let Some(link) = group.list_link(tx, ctx).await? {
                        links.push(link);
                    }
                }
            }
            if !links.is_empty() {
                layout["admin_pages"] = links.into();
            }
            screen.map_or(config.list, |page| page.template)
        } else {
            "list.html"
        };
        drop(read);
        if admin && let Some(receipt) = ctx.query.get("result").and_then(Value::as_str) {
            let receipt = ctx.state.results(ctx.require_user()?, self.name, receipt)?;
            if !receipt.is_null() {
                layout["results"] = receipt["items"].clone();
                layout["action_message"] = receipt["message"].clone();
                layout["result_label"] = receipt["label"].clone();
                layout["result_publishing"] = receipt["publishing"].clone();
            }
        }
        let url = |page: u32| super::listing::url(ctx, admin, "page", &page.to_string());
        if page > 1 {
            layout["prev_url"] = url(page - 1).into()
        }
        if rows.has_next
            && let Some(next) = page.checked_add(1)
        {
            layout["next_url"] = url(next).into()
        }
        ctx.render(template, layout, 200)
    }

    async fn form(
        &self,
        ctx: &mut Context,
        id: Option<M::Id>,
        admin: bool,
        issue: Option<&super::inline::Issue>,
    ) -> Result<Response> {
        let inline = self.inlines(admin).next().is_some();
        let member = if !self.has_pickers() && !inline {
            self.member_snapshot(ctx, admin).await?
        } else {
            Some(self.actor_snapshot(ctx, admin).await?)
        };
        let actor = ctx.require_user()?;
        if admin && !self.manages(Some(actor)) {
            return Err(Error::Forbidden);
        }
        let mut layout = self.layout(ctx)?;
        let mut read = if inline || id.is_some() || self.has_pickers() {
            Some(Read::open(ctx, member).await?)
        } else {
            None
        };
        let row = if let Some(id) = id {
            let db = read.as_mut().ok_or(Error::Internal)?.connection();
            let visible = self.one(db, Some(actor), id).await?;
            if !visible.row.allows(actor, Action::Edit) {
                return Err(Error::Forbidden);
            }
            self.present_detail(ctx, db, &visible, admin, &mut layout)
                .await?;
            if admin {
                // A visible column can become read-only for one staff role
                // or row. Never reuse untrusted submitted values here.
                let cells = layout["fields"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|cell| {
                        M::FIELDS.iter().any(|field| {
                            let options = self.rules.options(field);
                            self.rules.name(field) == cell["name"]
                                && options.writable(field, false)
                                && !visible.access.permits_input(field, false)
                        })
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                layout["read_only_fields"] = cells.into();
            }
            // A stale form must not silently acquire the newest revision.
            layout["version"] = ctx
                .data
                .get("version")
                .cloned()
                .unwrap_or_else(|| json!(visible.row.revision()));
            Some(visible.row)
        } else {
            if !self.can_create(Some(actor)) {
                return Err(Error::Forbidden);
            }
            None
        };
        layout["kind"] = match (admin, row.is_some()) {
            (false, false) => "new",
            (false, true) => "edit",
            (true, false) => "add",
            (true, true) => "change",
        }
        .into();
        layout["action"] = ctx.path.clone().into();
        let mut fields = self.form_fields(actor, row.as_ref());
        if admin {
            self.arrange_admin_fields(actor, row.as_ref(), &mut fields, &mut layout);
        }
        layout["fields"] = fields.into();
        if !ctx.read_only {
            layout["values"] = Value::Object(ctx.data.clone());
        }
        if self.has_pickers() {
            let db = read.as_mut().ok_or(Error::Internal)?.connection();
            self.picker_fields(ctx, db, &mut layout, row.as_ref())
                .await?;
        }
        if inline {
            let Some(Read::Snapshot(tx)) = &mut read else {
                return Err(Error::Internal);
            };
            self.inline_fields(tx, ctx, id, &mut layout, issue, admin)
                .await?;
        }
        drop(read);
        if let Some(error) = issue.filter(|e| e.row.is_none()).map(|e| &e.error) {
            layout["errors"] = match error {
                Error::Validation(_) => response::fields(error, ctx.ko),
                _ => json!([{"path":[],"code":error.code()}]),
            };
        }
        ctx.render("form.html", layout, issue.map_or(200, |e| e.error.status()))
    }

    async fn bulk(&self, ctx: &Context, mode: Batch) -> Result<Response> {
        input::only(&ctx.data, &["selected"])?;
        let selected = ctx
            .data
            .get("selected")
            .and_then(Value::as_array)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error::field("selected", "required"))?;
        let mut ids = BTreeSet::new();
        let mut batch = Vec::new();
        for entry in selected {
            let (id, version) = entry
                .as_str()
                .and_then(|s| s.split_once(':'))
                .ok_or(Error::Invalid("selection"))?;
            let id = id.parse::<M::Id>()?;
            if !ids.insert(id.object_id()) {
                return Err(Error::Invalid("duplicate selection"));
            }
            input::positive_int(version)?;
            batch.push((id, version));
        }
        let op = self.operation(mode.action)?;
        let mut results = vec![];
        let mut failures = crate::operations::log::Batch::default();
        let input = |version: &str| {
            let mut fields = input::Fields::new();
            fields.insert("version".into(), version.into());
            fields
        };
        if mode.atomic {
            // Lock in key order even if two operators selected the same
            // objects in opposite orders. Report in the submitted order.
            let mut ordered = batch.clone();
            ordered.sort_by_key(|(id, _)| id.object_id());
            let mut tx = Some(ctx.state.transaction().await?);
            let mut failure = None;
            for (id, version) in ordered {
                match self
                    .stage(
                        tx.take().ok_or(Error::Internal)?,
                        ctx,
                        Some(id),
                        Mutation::Transition(mode.action, &input(version)),
                        true,
                    )
                    .await
                {
                    Ok((next, _)) => tx = Some(next),
                    Err(err) => {
                        failures.reject(&err);
                        failure = Some((id.object_id(), err.code()));
                        break;
                    }
                }
            }
            if let Some(tx) = tx {
                tx.commit().await?;
            }
            for (id, _) in batch {
                let code = match failure {
                    Some((failed, code)) if failed == id.object_id() => code,
                    Some(_) => "rolled_back",
                    None => self.success_code(op),
                };
                results.push(json!({"id":id,"code":code}));
            }
        } else {
            for (id, version) in batch {
                let code = match self
                    .change(
                        ctx,
                        Some(id),
                        Mutation::Transition(mode.action, &input(version)),
                        true,
                    )
                    .await
                {
                    Ok(_) => self.success_code(op),
                    Err(e) => {
                        failures.reject(&e);
                        e.code()
                    }
                };
                results.push(json!({"id":id,"code":code}));
            }
        }
        ctx.state.remember(
            ctx.require_user()?,
            self.name,
            &ctx.id,
            json!({"items":results, "label":self.action_label(op), "publishing":self.publishing(op)}),
        )?;
        let mut response = Response::redirect(&format!(
            "{}?result={}",
            self.link(ctx, "admin", "list", None)?,
            ctx.id
        ))?;
        if failures.denied != 0 || failures.failed != 0 {
            response.0.extensions_mut().insert(failures);
        }
        Ok(response)
    }
}
