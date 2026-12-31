//! Keep HTTP and background delivery on the exact registered resource.
//! Both honor its narrower filters and optional organization selector.
use axum::http::{HeaderValue, Method, header};
use futures_util::future::BoxFuture;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::sync::Arc;

use super::{Action, Policy, Resource, bind, command::Mutation};
use crate::{
    AttachedFile, Attachment, AttachmentRef, AttachmentStream, Error, Result,
    app::{Registry, Runtime},
    attachments::{Batch, Files, Reader, Record},
    auth::{Actor, Session},
    data::{RecordKey, Revision},
    db::{Conn, TxMode},
    input,
    route::PathKind,
    spec::Operation,
    web::{BodyKind, Context, Endpoint, Format, Response},
};

#[derive(Clone, Copy)]
pub(super) enum Change<'a> {
    Set(&'a Batch),
    Remove(&'a str),
}

#[derive(Clone, Copy)]
enum Route {
    List,
    Download,
    Replace,
    Remove,
}

#[derive(Clone, Copy)]
enum Recipient<'a> {
    Session(&'a Session),
    Job(i64),
    Guest,
}

#[derive(Clone, Copy)]
struct Selection<'a> {
    recipient: Recipient<'a>,
    admin: bool,
    org: Option<&'a str>,
    slot: Option<&'a str>,
    version: Option<i64>,
    file: Option<&'a str>,
}

impl<'a> Selection<'a> {
    fn job(account: i64, reference: AttachmentRef<'a>, file: Option<&'a str>) -> Self {
        Self {
            recipient: Recipient::Job(account),
            admin: false,
            org: reference.organization,
            slot: Some(reference.slot),
            version: Some(reference.version),
            file,
        }
    }
}

impl<M: Policy<Site>, Site: 'static> Reader for Resource<M, Site> {
    fn read<'a>(
        &'a self,
        state: &'a Runtime,
        account_id: i64,
        reference: AttachmentRef<'a>,
        file_id: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<AttachedFile>>> {
        Box::pin(async move {
            let owner = reference.owner.parse().map_err(|_| Error::NotFound)?;
            self.download(
                state,
                owner,
                Selection::job(account_id, reference, file_id),
                |files, records| Box::pin(files.load(records)),
            )
            .await
        })
    }

    fn stream<'a>(
        &'a self,
        state: &'a Runtime,
        account_id: i64,
        reference: AttachmentRef<'a>,
        file_id: &'a str,
    ) -> BoxFuture<'a, Result<AttachmentStream>> {
        Box::pin(async move {
            let owner = reference.owner.parse().map_err(|_| Error::NotFound)?;
            self.download(
                state,
                owner,
                Selection::job(account_id, reference, Some(file_id)),
                |files, records| Box::pin(files.stream(records)),
            )
            .await
        })
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Register a named document slot on a versioned resource. Public
    /// pages and staff editors get their own upload and download controls.
    pub fn attachment(mut self, slot: Attachment<M>) -> Self {
        self.attachments.push(slot);
        self
    }

    pub(super) fn register_files(
        self: &Arc<Self>,
        registry: &mut Registry,
        key: PathKind,
    ) -> Result<()> {
        if self.attachments.is_empty() {
            return Ok(());
        }
        if self.read_only
            || Self::revision().is_none()
            || (self.api.is_none() && self.pages.is_none() && self.admin.is_none())
        {
            return Err(Error::Schema(format!(
                "{} attachments require a writable resource with a revision",
                self.name
            )));
        }
        registry
            .files
            .register(M::TABLE, self.name, &self.attachments, self.clone())?;
        // Staff links always target their own surface. A staff-only editor
        // must not depend on an API or publish a public download route.
        for (base, group, format, admin) in [
            (self.api.as_deref(), "", Format::Api, false),
            (self.pages.as_deref(), "page_", Format::Html, false),
            (
                self.admin.as_ref().map(|a| a.base.as_str()),
                "admin_",
                Format::Html,
                true,
            ),
        ] {
            let Some(base) = base else { continue };
            let api = format == Format::Api;
            let mut add = |name: &str, path: &str, method, body, spec, route| {
                let resource = self.clone();
                registry.endpoints.push(
                    Endpoint::new(
                        format!("{group}{}_{name}", self.prefix()),
                        method,
                        format!("{base}{{id}}/files/{path}"),
                        format,
                        body,
                        spec,
                        move |ctx| {
                            let resource = resource.clone();
                            async move { resource.file_request(ctx, route, admin).await }
                        },
                    )
                    .for_resource(key, self.organization_kind()),
                );
            };
            if api {
                add(
                    "files",
                    "",
                    Method::GET,
                    BodyKind::Empty,
                    Some(Operation::Files),
                    Route::List,
                );
            }
            // Existing browser pages keep using the API's download URL.
            if api || admin || self.api.is_none() {
                add(
                    "file",
                    "{file_id}/",
                    Method::GET,
                    BodyKind::Empty,
                    api.then_some(Operation::Download),
                    Route::Download,
                );
            }
            if admin && !self.admin_writable() {
                continue;
            }
            add(
                "files_replace",
                "",
                Method::POST,
                BodyKind::Files(self.name),
                api.then(|| {
                    Operation::FilesReplace(self.attachments.iter().map(|s| s.limits).collect())
                }),
                Route::Replace,
            );
            add(
                "file_delete",
                if api {
                    "{file_id}/"
                } else {
                    "{file_id}/delete/"
                },
                if api { Method::DELETE } else { Method::POST },
                if api { BodyKind::Empty } else { BodyKind::Form },
                api.then_some(Operation::FileDelete),
                Route::Remove,
            );
        }
        Ok(())
    }

    fn slot(&self, name: &str) -> Result<&Attachment<M>> {
        self.attachments
            .iter()
            .find(|slot| slot.limits.slot == name)
            .ok_or(Error::NotFound)
    }

    fn file_version(&self, row: &M, actor: Option<&Actor>) -> Result<Revision> {
        let fields = Self::access(actor, Some(row));
        if !fields.permits(M::field("id")?)
            || !fields.permits(Self::revision().ok_or(Error::Internal)?)
        {
            return Err(Error::NotFound);
        }
        row.revision().ok_or(Error::Internal)
    }

    async fn selection(
        &self,
        state: &Runtime,
        id: M::Id,
        request: Selection<'_>,
    ) -> Result<(Revision, Vec<Record>)> {
        let mut tx = state.transaction_for(TxMode::Snapshot, None).await?;
        let auth = state.auth.as_ref().ok_or(Error::LoginRequired)?;
        let mut actor = match request.recipient {
            Recipient::Job(user) => Some(auth.active_recipient(tx.connection_mut(), user).await?),
            Recipient::Session(session) => {
                Some(auth.reader_on(tx.connection_mut(), session).await?)
            }
            Recipient::Guest => None,
        };
        match (&self.organization, request.org) {
            (Some(org), Some(key)) => {
                org.admit(&mut tx, actor.as_mut().ok_or(Error::LoginRequired)?, key)
                    .await?
            }
            (None, None) => (),
            _ => return Err(Error::NotFound),
        }
        let actor = actor.as_ref();
        if request.admin && !self.admin_allows(actor) {
            return Err(Error::Forbidden);
        }
        let row = self
            .key_query(actor)?
            .get_on(tx.connection_mut(), id)
            .await?;
        let revision = self.file_version(&row, actor)?;
        if let Some(name) = request.slot
            && !(self.slot(name)?.read)(&row, actor)
        {
            return Err(Error::NotFound);
        }
        if request.version.is_some_and(|v| v != revision.get()) {
            return Err(Error::StaleVersion);
        }
        let mut records = state
            .files()?
            .linked(tx.connection_mut(), M::TABLE, &id.to_string())
            .await?;
        tx.rollback().await?;
        records.retain(|file| {
            request.file.is_none_or(|expected| expected == file.id)
                && request.slot.is_none_or(|slot| slot == file.slot)
                && self
                    .slot(&file.slot)
                    .is_ok_and(|slot| (slot.read)(&row, actor))
        });
        if request.file.is_some() && records.is_empty() {
            return Err(Error::NotFound);
        }
        Ok((revision, records))
    }

    async fn download<T>(
        &self,
        state: &Runtime,
        id: M::Id,
        request: Selection<'_>,
        read: for<'a> fn(&'a Files, &'a [Record]) -> BoxFuture<'a, Result<T>>,
    ) -> Result<T> {
        let before = self.selection(state, id, request).await?;
        // No database connection is held across provider I/O. Re-check
        // permissions even if an old object disappeared during the read.
        let bytes = read(state.files()?, &before.1).await;
        if self.selection(state, id, request).await? != before {
            return Err(Error::NotFound);
        }
        bytes
    }

    fn file_metadata(&self, ctx: &Context, id: M::Id, file: &Record, admin: bool) -> Result<Value> {
        let group = if admin {
            "admin_"
        } else if self.api.is_some() {
            ""
        } else {
            "page_"
        };
        let url = self.resource_url(
            ctx,
            &format!("{group}{}_file", self.prefix()),
            &[("id", &id.to_string()), ("file_id", &file.id)],
        )?;
        Ok(json!({"id":file.id, "slot":file.slot, "name":file.name, "size":file.size, "url":url}))
    }

    fn files_response(
        &self,
        ctx: &Context,
        id: M::Id,
        version: Revision,
        files: &[Record],
    ) -> Result<Response> {
        let files = files
            .iter()
            .map(|f| self.file_metadata(ctx, id, f, false))
            .collect::<Result<Vec<_>>>()?;
        ctx.json(json!({"version":version,"files":files}))
    }

    async fn file_request(&self, mut ctx: Context, route: Route, admin: bool) -> Result<Response> {
        if admin {
            ctx.require_user()?;
        }
        let id = ctx.key::<M>()?;
        let owner = id.to_string();
        let deleting = matches!(route, Route::Remove) && !ctx.form;
        input::only(&ctx.query, if deleting { &["version"] } else { &[] })?;
        match route {
            Route::List | Route::Download => {
                let selection = Selection {
                    admin,
                    recipient: if ctx.actor().is_some() {
                        Recipient::Session(ctx.session()?)
                    } else {
                        Recipient::Guest
                    },
                    org: ctx.params.get("org").map(String::as_str),
                    slot: None,
                    version: None,
                    file: ctx.params.get("file_id").map(String::as_str),
                };
                if matches!(route, Route::List) {
                    let (version, files) = self.selection(&ctx.state, id, selection).await?;
                    return self.files_response(&ctx, id, version, &files);
                }
                let file = self
                    .download(&ctx.state, id, selection, |files, records| {
                        Box::pin(files.stream(records))
                    })
                    .await?;
                let name = utf8_percent_encode(&file.name, NON_ALPHANUMERIC);
                let disposition = HeaderValue::from_str(&format!(
                    "attachment; filename=\"download.bin\"; filename*=UTF-8''{name}"
                ))
                .map_err(|_| Error::Storage)?;
                let size = HeaderValue::from(file.size);
                let mut response = Response::attachment(
                    disposition,
                    "application/octet-stream",
                    file.into_chunks(),
                )?;
                response
                    .0
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, size);
                return Ok(response);
            }
            Route::Remove => {
                let change = Change::Remove(ctx.param("file_id")?);
                self.change(&ctx, Some(id), Mutation::Files(change), admin)
                    .await?;
                if !ctx.form {
                    return Ok(Response::empty());
                }
            }
            Route::Replace => {
                let uploads = ctx.files.take().ok_or(Error::Invalid("files"))?;
                let mut tx = self.actor_snapshot(&mut ctx, admin).await?;
                let actor = ctx.require_user()?;
                let row = self
                    .key_query(Some(actor))?
                    .get_on(tx.connection_mut(), id)
                    .await?;
                let revision = self.file_version(&row, Some(actor))?;
                if (admin && !self.manages(Some(actor))) || !row.allows(actor, Action::Edit) {
                    return Err(Error::Forbidden);
                }
                let mut checks = Vec::new();
                for file in &uploads.records {
                    let slot = self.slot(&file.slot)?;
                    if !slot.writable(&row, actor) {
                        return Err(Error::Forbidden);
                    }
                    checks.push(slot.validation);
                }
                if bind::expected(&ctx.data, true, Some("version"))? != Some(revision) {
                    return Err(Error::StaleVersion);
                }
                tx.rollback().await?;
                let uploads = uploads.validate(checks).await?;
                let files = ctx.state.files()?;
                let batch = files.stage(M::TABLE, &owner, uploads).await?;
                let changed = match self
                    .change(&ctx, Some(id), Mutation::Files(Change::Set(&batch)), admin)
                    .await
                {
                    Ok(changed) => changed,
                    Err(error) => {
                        if !matches!(error, Error::CommitUnknown) {
                            files.abort(&batch, M::TABLE, &owner).await;
                        }
                        return Err(error);
                    }
                };
                if !ctx.form {
                    return self.files_response(
                        &ctx,
                        id,
                        changed.revision.ok_or(Error::Internal)?,
                        &batch.records,
                    );
                }
            }
        }
        let area = if admin { "admin" } else { "page" };
        Response::redirect(&self.link(&ctx, area, "detail", Some(id.object_id()))?)
    }

    /// Called only after the normal edit policy and expected owner version
    /// passed inside the command transaction.
    pub(super) async fn apply_files(
        &self,
        ctx: &Context,
        conn: &mut Conn,
        current: &M,
        actor: &Actor,
        change: Change<'_>,
    ) -> Result<&'static str> {
        self.file_version(current, Some(actor))?;
        let files = ctx.state.files()?;
        let owner = current.id().to_string();
        match change {
            Change::Set(batch) => {
                for file in &batch.records {
                    if !self.slot(&file.slot)?.writable(current, actor) {
                        return Err(Error::Forbidden);
                    }
                }
                files.replace(conn, M::TABLE, &owner, batch).await?;
                Ok("files.set")
            }
            Change::Remove(id) => {
                let linked = files.linked(conn, M::TABLE, &owner).await?;
                let file = linked.iter().find(|f| f.id == id).ok_or(Error::NotFound)?;
                let slot = self.slot(&file.slot)?;
                if !(slot.read)(current, Some(actor)) {
                    return Err(Error::NotFound);
                }
                if !slot.writable(current, actor) {
                    return Err(Error::Forbidden);
                }
                files.retire(conn, M::TABLE, &owner, Some(id)).await?;
                Ok("files.remove")
            }
        }
    }

    pub(super) async fn file_controls(
        &self,
        ctx: &Context,
        conn: &mut Conn,
        row: &M,
        admin: bool,
    ) -> Result<Value> {
        let area = if admin { "admin" } else { "page" };
        let actor = ctx.actor();
        if self.file_version(row, actor).is_err() {
            return Ok(Value::Null);
        }
        let id = row.id();
        let editable =
            actor.filter(|a| (!admin || self.manages(actor)) && row.allows(a, Action::Edit));
        let mut inputs = Vec::new();
        for slot in &self.attachments {
            if editable.is_some_and(|a| slot.writable(row, a)) {
                inputs.push(json!({"name":slot.limits.slot,"label":slot.label,"max_count":slot.limits.max_count,
                    "max_bytes":slot.limits.max_bytes}));
            }
        }
        let mut items = Vec::new();
        for file in ctx
            .state
            .files()?
            .linked(conn, M::TABLE, &id.to_string())
            .await?
        {
            let Ok(slot) = self.slot(&file.slot) else {
                continue;
            };
            if !(slot.read)(row, actor) {
                continue;
            }
            let mut item = self.file_metadata(ctx, id, &file, admin)?;
            item["label"] = slot.label.into();
            if editable.is_some_and(|a| slot.writable(row, a)) {
                item["remove"] = self
                    .resource_url(
                        ctx,
                        &format!("{area}_{}_file_delete", self.prefix()),
                        &[("id", &id.to_string()), ("file_id", &file.id)],
                    )?
                    .into();
            }
            items.push(item);
        }
        let mut controls = json!({"items":items,"inputs":inputs});
        if !inputs.is_empty() {
            controls["upload"] = self
                .link(ctx, area, "files_replace", Some(id.object_id()))?
                .into();
        }
        Ok(controls)
    }
}
