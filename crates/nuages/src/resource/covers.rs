use axum::http::Method;
use serde_json::{Value, json};

use super::{Action, Policy, Resource, bind, command::Mutation};
use crate::{
    Error, Result,
    data::{ObjectId, RecordKey, Revision},
    media::{ImageOptions, Media},
    spec::Operation,
    web::{BodyKind, Context, Format, Response},
};

#[derive(Clone, Copy)]
pub(super) enum Route {
    Current,
    Replace,
    Detach,
    Display,
    Thumb,
}

type Definition = (
    &'static str,
    String,
    Method,
    Format,
    BodyKind,
    Option<Operation>,
    Route,
);

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn media<'a>(&self, ctx: &'a Context) -> Result<&'a Media> {
        ctx.state.media.get(self.name).ok_or(Error::NotFound)
    }

    pub(super) fn cover_routes(&self, options: &ImageOptions, admin: bool) -> Vec<Definition> {
        let (api, pages) = if admin {
            (None, self.admin.as_ref().map(|site| site.base.as_str()))
        } else {
            (self.api.as_deref(), self.pages.as_deref())
        };
        let Some(root) = pages.or(api) else {
            return vec![];
        };
        let upload = BodyKind::Upload {
            limit: options.max_upload_bytes,
        };
        let mut routes = vec![];
        if let Some(base) = api {
            let path = format!("{base}{{id}}/cover/");
            routes.extend([
                (
                    "cover_get",
                    path.clone(),
                    Method::GET,
                    Format::Api,
                    BodyKind::Empty,
                    Some(Operation::CoverGet),
                    Route::Current,
                ),
                (
                    "cover_upload",
                    path.clone(),
                    Method::POST,
                    Format::Api,
                    upload,
                    Some(Operation::CoverUpload),
                    Route::Replace,
                ),
                (
                    "cover_delete",
                    path,
                    Method::DELETE,
                    Format::Api,
                    BodyKind::Empty,
                    Some(Operation::CoverDelete),
                    Route::Detach,
                ),
            ]);
        }
        for (name, role, path) in [
            ("display", Route::Display, "display"),
            ("thumb", Route::Thumb, "thumb"),
        ] {
            routes.push((
                name,
                format!("{root}{{id}}/cover/{{file_id}}/{path}/"),
                Method::GET,
                if admin { Format::Html } else { Format::Api },
                BodyKind::Empty,
                (!admin).then_some(Operation::Image),
                role,
            ));
        }
        if let Some(base) = pages.filter(|_| !admin || self.admin_writable()) {
            routes.extend([
                (
                    "cover",
                    format!("{base}{{id}}/cover/"),
                    Method::POST,
                    Format::Html,
                    upload,
                    None,
                    Route::Replace,
                ),
                (
                    "cover_delete",
                    format!("{base}{{id}}/cover/delete/"),
                    Method::POST,
                    Format::Html,
                    BodyKind::Form,
                    None,
                    Route::Detach,
                ),
            ]);
        }
        routes
    }

    pub(super) fn cover_metadata(
        &self,
        ctx: &Context,
        id: ObjectId,
        file: &str,
        rev: Revision,
        admin: bool,
    ) -> Result<Value> {
        let area = if admin { "admin_" } else { "" };
        let url = |role| {
            self.resource_url(
                ctx,
                &format!("{area}{}_{}", self.prefix(), role),
                &[("id", &id.to_string()), ("file_id", file)],
            )
        };
        Ok(
            json!({"id":file, "version":rev,"display_url":url("display")?,"thumbnail_url":url("thumb")?}),
        )
    }

    pub(super) async fn cover_command(
        &self,
        mut ctx: Context,
        action: Route,
        id: M::Id,
        admin: bool,
    ) -> Result<Response> {
        let member = if matches!(action, Route::Detach) {
            None // The write transaction performs the membership check.
        } else {
            self.member_snapshot(&mut ctx, admin).await?
        };
        let upload = ctx.upload.take();
        let media = self.media(&ctx)?;
        let response = match action {
            Route::Replace => {
                let actor = ctx.require_user()?;
                // No connection is held during an image transform. Authorization
                // and expected version are checked again at the write boundary.
                {
                    let mut read = super::organization::Read::open(&ctx, member).await?;
                    let row = self
                        .key_query(Some(actor))?
                        .get_on(read.connection(), id)
                        .await?;
                    let revision = self.media_revision(&row, Some(actor))?;
                    if (admin && !self.manages(Some(actor))) || !row.allows(actor, Action::Edit) {
                        return Err(Error::Forbidden);
                    }
                    if bind::expected(&ctx.data, true, Some("version"))? != Some(revision) {
                        return Err(Error::StaleVersion);
                    }
                }
                let stage = media.stage(upload.ok_or(Error::Invalid("file"))?).await?;
                match self
                    .change(&ctx, Some(id), Mutation::Attach(&stage), admin)
                    .await
                {
                    Ok(result) => {
                        let Some(version) = result.visible_revision else {
                            return self.hidden_media_reply(&ctx, admin);
                        };
                        ctx.json(self.cover_metadata(
                            &ctx,
                            id.object_id(),
                            &stage.id,
                            version,
                            admin,
                        )?)?
                    }
                    Err(e) => {
                        if !matches!(e, Error::CommitUnknown) && media.abort(&stage).await.is_ok() {
                            let _ = media.cleanup().await;
                        }
                        return Err(e);
                    }
                }
            }
            Route::Detach => {
                let result = self.change(&ctx, Some(id), Mutation::Detach, admin).await?;
                if result.visible_revision.is_none() {
                    return self.hidden_media_reply(&ctx, admin);
                }
                Response::empty()
            }
            _ => {
                let mut tx = match member {
                    Some(tx) => tx,
                    None => {
                        ctx.state
                            .transaction_for(crate::db::TxMode::Read, None)
                            .await?
                    }
                };
                let row = self
                    .key_query(ctx.actor())?
                    .get_on(tx.connection_mut(), id)
                    .await?;
                let revision = self.media_revision(&row, ctx.actor())?;
                let file = media
                    .current(tx.connection_mut(), M::TABLE, id.object_id())
                    .await?
                    .ok_or(Error::NotFound)?;
                tx.rollback().await?;
                if matches!(action, Route::Current) {
                    return ctx.json(self.cover_metadata(
                        &ctx,
                        id.object_id(),
                        &file,
                        revision,
                        admin,
                    )?);
                }
                if ctx.param("file_id")? != file {
                    return Err(Error::NotFound);
                }
                let role = if matches!(action, Route::Thumb) {
                    "thumb"
                } else {
                    "display"
                };
                let (bytes, mime) = media.read(&file, role).await?;
                return Ok(Response::bytes(bytes, mime));
            }
        };
        if ctx.form {
            let area = if admin { "admin" } else { "page" };
            Response::redirect(&self.link(&ctx, area, "detail", Some(id.object_id()))?)
        } else {
            Ok(response)
        }
    }
}
