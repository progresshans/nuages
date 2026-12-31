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

    fn variant_root(&self) -> &str {
        self.pages
            .as_deref()
            .or(self.api.as_deref())
            .or_else(|| {
                self.organization_kind()?;
                self.admin.as_ref().map(|admin| admin.base.as_str())
            })
            .unwrap_or("/")
    }

    pub(super) fn cover_routes(&self, options: &ImageOptions) -> Vec<Definition> {
        let upload = BodyKind::Upload {
            limit: options.max_upload_bytes,
        };
        let mut routes = vec![];
        if let Some(base) = &self.api {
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
        let root = self.variant_root();
        for (name, role, path) in [
            ("display", Route::Display, "display"),
            ("thumb", Route::Thumb, "thumb"),
        ] {
            routes.push((
                name,
                format!("{root}{{id}}/cover/{{file_id}}/{path}/"),
                Method::GET,
                Format::Api,
                BodyKind::Empty,
                Some(Operation::Image),
                role,
            ));
        }
        if let Some(base) = &self.pages {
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
        rev: Option<Revision>,
    ) -> Result<Value> {
        let url = |role| {
            self.resource_url(
                ctx,
                &format!("{}_{}", self.prefix(), role),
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
    ) -> Result<Response> {
        let member = if matches!(action, Route::Detach) {
            None // The write transaction performs the membership check.
        } else {
            self.member_snapshot(&mut ctx, false).await?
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
                    if !row.allows(actor, Action::Edit) {
                        return Err(Error::Forbidden);
                    }
                    if bind::expected(&ctx.data, true, Some("version"))? != row.revision() {
                        return Err(Error::StaleVersion);
                    }
                }
                let stage = media.stage(upload.ok_or(Error::Invalid("file"))?).await?;
                match self
                    .change(&ctx, Some(id), Mutation::Attach(&stage), false)
                    .await
                {
                    Ok(result) => ctx.json(self.cover_metadata(
                        &ctx,
                        id.object_id(),
                        &stage.id,
                        result.revision,
                    )?)?,
                    Err(e) => {
                        if !matches!(e, Error::CommitUnknown) && media.abort(&stage).await.is_ok() {
                            let _ = media.cleanup().await;
                        }
                        return Err(e);
                    }
                }
            }
            Route::Detach => {
                self.change(&ctx, Some(id), Mutation::Detach, false).await?;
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
                        row.revision(),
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
            Response::redirect(&self.link(&ctx, "page", "detail", Some(id.object_id()))?)
        } else {
            Ok(response)
        }
    }
}
