//! Every entry point, including admin bulk actions, uses this transaction.
use serde_json::Value;

use super::{Action, Policy, Resource, bind::expected};
use crate::{
    Error, Result,
    data::{ObjectId, RecordKey, insert},
    effects::Event,
    input::{self, Fields},
    web::Context,
};

pub(super) enum Mutation<'a> {
    Create,
    Edit,
    Delete,
    Transition,
    #[cfg(feature = "images")]
    Attach(&'a crate::media::Staged),
    #[cfg(feature = "images")]
    Detach,
    Bulk(&'a Fields),
}

pub(super) struct Changed {
    pub id: ObjectId,
    pub data: Value,
    #[cfg(feature = "images")]
    pub revision: Option<crate::data::Revision>,
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Reserve the SQLite writer first, then authorize against the newest
    /// account, scope, object and field policy on the very same connection.
    pub(super) async fn change(
        &self,
        ctx: &Context,
        id: Option<M::Id>,
        mutation: Mutation<'_>,
        admin: bool,
    ) -> Result<Changed> {
        if self.read_only {
            return Err(Error::Method);
        }
        ctx.require_user()?;
        let mut tx = ctx.state.pool.begin_write().await?;
        let actor = ctx.auth()?.actor_on(&mut tx, ctx.session()?).await?;
        if admin && !self.admin_allows(Some(&actor)) {
            return Err(Error::Forbidden);
        }
        let query = self.query(Some(&actor))?;
        #[cfg(feature = "images")]
        let mut media_changed = matches!(mutation, Mutation::Attach(_) | Mutation::Detach);
        let (key, action, fields, rev, deleted, notify) = match mutation {
            Mutation::Create => {
                if !self.can_create(Some(&actor)) {
                    return Err(Error::Forbidden);
                }
                let values = Self::bind(&actor, None, &ctx.data, ctx.form)?;
                let fields = values.iter().map(|v| v.field().name).collect::<Vec<_>>();
                let row = insert(&mut tx, values).await?;
                (row.id(), "create", fields, row.revision(), false, false)
            }
            _ => {
                let id = id.ok_or(Error::Invalid("id"))?;
                let current = query.get_for_update(&mut tx, id).await?;
                let action = match mutation {
                    Mutation::Delete => Action::Delete,
                    Mutation::Transition | Mutation::Bulk(_) => {
                        self.transition.as_ref().ok_or(Error::NotFound)?.action
                    }
                    _ => Action::Edit,
                };
                if !current.allows(&actor, action) {
                    return Err(Error::Forbidden);
                }
                let mut is_text = ctx.form;
                let incoming = match mutation {
                    Mutation::Bulk(item) => item,
                    Mutation::Delete if !ctx.form => {
                        is_text = true;
                        &ctx.query
                    }
                    #[cfg(feature = "images")]
                    Mutation::Detach if !ctx.form => {
                        is_text = true;
                        &ctx.query
                    }
                    #[cfg(feature = "images")]
                    Mutation::Attach(_) => {
                        is_text = true;
                        &ctx.data
                    }
                    _ => &ctx.data,
                };
                // HTML and multipart use the transport key "version". JSON
                // and a resource DELETE query use the declared revision field.
                let revision = Self::revision().map(|field| {
                    #[cfg(feature = "images")]
                    if matches!(mutation, Mutation::Attach(_) | Mutation::Detach) {
                        return "version";
                    }
                    if ctx.form { "version" } else { field.name }
                });
                if !matches!(mutation, Mutation::Edit) {
                    input::only(incoming, revision.as_slice())?;
                }
                let version = expected(incoming, is_text, revision)?;
                if version != current.revision() {
                    return Err(Error::StaleVersion);
                }
                if matches!(mutation, Mutation::Delete) {
                    #[cfg(feature = "images")]
                    // A row can be deleted through another writable resource
                    // that has no upload endpoints. All local stores share the
                    // attachment ledger, keyed by storage table, not URL name.
                    if let Some(media) = ctx.state.media.values().next() {
                        media_changed = media.detach(&mut tx, M::TABLE, id.object_id()).await?;
                    }
                    query.delete(&mut tx, id, version).await?;
                    (id, "delete", vec![], version, true, false)
                } else {
                    let (action_name, values, notify) = match mutation {
                        Mutation::Edit => (
                            "edit",
                            Self::bind(&actor, Some(&current), incoming, ctx.form)?,
                            false,
                        ),
                        Mutation::Transition | Mutation::Bulk(_) => {
                            let op = self.transition.as_ref().ok_or(Error::NotFound)?;
                            (
                                action.name(),
                                (op.apply)(&current)?,
                                self.notify == Some(action),
                            )
                        }
                        #[cfg(feature = "images")]
                        Mutation::Attach(file) => {
                            self.media(ctx)?
                                .attach(&mut tx, M::TABLE, id.object_id(), file)
                                .await?;
                            ("cover.set", vec![], false)
                        }
                        #[cfg(feature = "images")]
                        Mutation::Detach => {
                            if !self
                                .media(ctx)?
                                .detach(&mut tx, M::TABLE, id.object_id())
                                .await?
                            {
                                return Err(Error::NotFound);
                            }
                            ("cover.remove", vec![], false)
                        }
                        _ => return Err(Error::Invalid("operation")),
                    };
                    // HTML posts every displayed control. Report only differences
                    // between the locked row and the values actually stored.
                    let submitted = values.iter().map(|v| v.field()).collect::<Vec<_>>();
                    let updated = query.update(&mut tx, id, version, values).await?;
                    let mut fields = Vec::new();
                    if M::AUDIT_REQUIRED {
                        for field in submitted {
                            if current.value(field) != updated.value(field) {
                                fields.push(field.name);
                            }
                        }
                        #[cfg(feature = "images")]
                        if media_changed {
                            fields.push("cover");
                        }
                    }
                    (id, action_name, fields, updated.revision(), false, notify)
                }
            }
        };
        Event {
            request_id: &ctx.id,
            actor: actor.id,
            resource: self.name,
            id: key.object_id(),
            action,
            fields: &fields,
            revision: rev.map(|n| n.get()),
        }
        .record(
            &mut tx,
            M::AUDIT_REQUIRED,
            notify,
            ctx.state.audit_scope(None),
        )
        .await?;
        // A transition may legitimately move the item out of the writer's
        // read scope. Never undo it or expose the post-transition values.
        let data = if deleted {
            Value::Null
        } else {
            match self.one(&mut tx, Some(&actor), key).await {
                Ok(item) => item.project(self, Some(&actor)),
                Err(Error::NotFound) => Value::Null,
                Err(other) => return Err(other),
            }
        };
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        #[cfg(feature = "images")]
        if media_changed
            && let Some(media) = ctx.state.media.values().next()
            && let Err(e) = media.cleanup().await
        {
            tracing::warn!(code = e.code(), "retired media cleanup deferred");
        }
        Ok(Changed {
            id: key.object_id(),
            data,
            #[cfg(feature = "images")]
            revision: rev,
        })
    }
}
