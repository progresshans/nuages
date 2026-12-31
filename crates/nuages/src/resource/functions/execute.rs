//! The browser selects keys and carries optimistic versions. Resolve the
//! original list conditions and current policy on the executing connection,
//! including for an operator who submits an action URL directly.
use super::{AdminResult, Callback, Work};
use crate::{
    Context, Error, Response, Result, Values,
    data::{ObjectId, RecordKey, Revision, current::borrowed},
    input::Fields,
    resource::{Policy, Resource, bind::expected, command::Mutation},
    web::{Credential, response},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

struct Submission {
    detail: bool,
    across: bool,
    selected: BTreeMap<ObjectId, Option<Revision>>,
    confirmed: Option<String>,
    fields: Fields,
}

impl Submission {
    fn parse<M: Policy<Site>, Site: 'static>(
        ctx: &Context,
        cb: &Callback,
        id: Option<M::Id>,
    ) -> Result<Self> {
        let mut fields = ctx.data.clone();
        let confirmed = fields
            .remove("confirmed")
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or(Error::Invalid("confirmation"))
            })
            .transpose()?;
        let mut selected = BTreeMap::new();
        let mut across = false;
        let versioned = Resource::<M, Site>::revision().is_some();
        if let Some(id) = id {
            if !ctx.query.is_empty() {
                return Err(Error::Invalid("unexpected query"));
            }
            let rev = expected(&fields, true, versioned.then_some("version"))?;
            if versioned {
                fields.remove("version");
            }
            selected.insert(id.object_id(), rev);
        } else {
            if let Some(value) = fields.remove("across") {
                if !cb.across || value != "1" {
                    return Err(Error::Invalid("selection"));
                }
                across = true;
            }
            let selection = fields.remove("selected");
            if !across {
                let rows = selection
                    .as_ref()
                    .and_then(Value::as_array)
                    .filter(|a| !a.is_empty())
                    .ok_or_else(|| Error::field("selected", "required"))?;
                for value in rows {
                    let (id, rev) = value
                        .as_str()
                        .and_then(|v| v.split_once(':'))
                        .ok_or(Error::Invalid("selection"))?;
                    let id = id.parse::<M::Id>()?.object_id();
                    let revision = match (versioned, rev) {
                        (true, rev) => Some(rev.parse::<Revision>()?),
                        (false, "") => None,
                        _ => return Err(Error::Invalid("version")),
                    };
                    if selected.insert(id, revision).is_some() {
                        return Err(Error::Invalid("duplicate selection"));
                    }
                }
            }
        }
        if !fields.is_empty() && (cb.form.is_none() || confirmed.is_none()) {
            return Err(Error::Invalid("action inputs"));
        }
        let selection = Self {
            detail: id.is_some(),
            across,
            selected,
            confirmed,
            fields,
        };
        if selection.confirmed.is_some() && !selection.requires_confirmation(cb) {
            return Err(Error::Invalid("unexpected confirmation"));
        }
        Ok(selection)
    }

    fn requires_confirmation(&self, cb: &Callback) -> bool {
        self.across || cb.confirm.is_some() || cb.form.is_some()
    }
}

// Tie the preview to the submitting session, staff endpoint and observed
// rows. Current permission, list and revision checks always run first.
fn preview(ctx: &Context, across: bool, keys: &[(ObjectId, Option<Revision>)]) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"nuages/admin-confirm/v1/");
    hash.update(ctx.path.as_bytes());
    hash.update([u8::from(across)]);
    for (id, rev) in keys {
        hash.update(format!("\n{id}:{}", rev.map_or(0, |r| r.get())).as_bytes());
    }
    Ok(hex::encode(
        ctx.session()?.submission_key(&hash.finalize())?,
    ))
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    fn prompt(
        &self,
        ctx: &Context,
        cb: &Callback,
        submission: &Submission,
        keys: &[(ObjectId, Option<Revision>)],
        fingerprint: String,
        error: Option<&Error>,
    ) -> Result<Response> {
        let mut layout = self.layout(ctx)?;
        let data = layout.as_object_mut().ok_or(Error::Internal)?;
        data.insert("heading".into(), cb.label.into());
        data.insert("question".into(), json!(cb.confirm));
        data.insert("all_matching".into(), submission.across.into());
        data.insert("count".into(), keys.len().into());
        data.insert("fingerprint".into(), fingerprint.into());
        let action = if submission.detail {
            data.insert(
                "version".into(),
                json!(keys.first().ok_or(Error::NotFound)?.1),
            );
            ctx.path.clone()
        } else {
            if !submission.across {
                let items = keys
                    .iter()
                    .map(|(id, rev)| {
                        format!(
                            "{id}:{}",
                            rev.map(|r| r.get().to_string()).unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>();
                data.insert("selected".into(), items.into());
            }
            self.listing_link(ctx, &cb.route(false))?
        };
        data.insert("action".into(), action.into());
        let fields = cb
            .form
            .iter()
            .flat_map(|form| form.widgets(ctx.actor()))
            .collect::<Vec<_>>();
        data.insert("fields".into(), fields.into());
        data.insert("values".into(), Value::Object(submission.fields.clone()));
        if let Some(error) = error {
            data.insert("errors".into(), response::fields(error, ctx.ko));
        }
        ctx.render(
            "admin_action.html",
            layout,
            error.map_or(200, |e| e.status()),
        )
    }

    pub(in crate::resource) async fn run_action(
        &self,
        ctx: &mut Context,
        index: usize,
        id: Option<M::Id>,
    ) -> Result<Response> {
        let cb = self.callbacks().get(index).ok_or(Error::NotFound)?;
        let submitted = Submission::parse::<M, Site>(ctx, cb, id)?;
        let prompt = submitted.requires_confirmation(cb) && submitted.confirmed.is_none();
        let lock = cb.writable && !prompt;
        let mut tx = if lock {
            let mut tx = ctx.state.transaction().await?;
            let actor = self.authorize_write(ctx, &mut tx).await?;
            let Some(Credential::Session(session)) = &mut ctx.credential else {
                return Err(Error::LoginRequired);
            };
            session.set_request_actor(actor)?;
            tx
        } else {
            self.actor_snapshot(ctx, true).await?
        };
        let actor = ctx.require_user()?;
        if !self.callback_access(actor, cb) {
            return Err(Error::Forbidden);
        }
        let (query, inputs) = if id.is_some() {
            (self.key_query(Some(actor))?, Default::default())
        } else {
            self.filtered(ctx, true)?
        };
        let ids = submitted
            .selected
            .keys()
            .map(|key| M::Id::from_object_id(*key))
            .collect::<Result<Vec<_>>>()?;
        let rows = query
            .action_rows(
                tx.connection_mut(),
                (!submitted.across).then_some(ids.as_slice()),
                lock,
            )
            .await?;
        let mut checked = Vec::with_capacity(rows.len());
        let mut keys = Vec::with_capacity(rows.len());
        let mut columns = self.columns(Some(actor), true);
        columns.retain(|f| self.list_scalar(f) && !f.kind.is_ref());
        for raw in rows {
            let model = M::decode(&raw)?;
            let access = Self::access(Some(actor), Some(&model));
            if !inputs.permits(&model, &access) {
                continue;
            }
            if !self.callback_row(actor, cb, &model, &access) {
                return Err(Error::Forbidden);
            }
            let id = model.id().object_id();
            let revision = model.revision();
            if !submitted.across && submitted.selected.get(&id) != Some(&revision) {
                return Err(Error::StaleVersion);
            }
            columns.retain(|field| access.permits(field));
            keys.push((id, revision));
            checked.push(raw);
        }
        if keys.is_empty() || !submitted.across && keys.len() != submitted.selected.len() {
            return Err(Error::NotFound);
        }
        let fingerprint = preview(ctx, submitted.across, &keys)?;
        if prompt {
            tx.rollback().await?;
            return self.prompt(ctx, cb, &submitted, &keys, fingerprint, None);
        }
        if submitted.confirmed.as_ref().is_some_and(|value| {
            !bool::from(subtle::ConstantTimeEq::ct_eq(
                value.as_bytes(),
                fingerprint.as_bytes(),
            ))
        }) {
            return Err(Error::StaleVersion);
        }
        let input = if let Some(form) = &cb.form {
            match form.bind(&submitted.fields, true, Some(actor)) {
                Ok(values) => values,
                Err(error @ Error::Validation(_)) => {
                    tx.rollback().await?;
                    return self.prompt(ctx, cb, &submitted, &keys, fingerprint, Some(&error));
                }
                Err(error) => return Err(error),
            }
        } else {
            Values::default()
        };
        let token = Arc::new(());
        let work = Work {
            tx,
            actor: actor.clone(),
            input,
            keys,
            rows: checked,
            readable: columns.iter().map(|f| f.name).collect(),
            writable: cb.writable,
            token: token.clone(),
        };
        // The selection holds the one active transaction. A handler must
        // not implicitly lease and commit a second connection on this task.
        let outcome = borrowed(async { (cb.handler)(work).await }).await?;
        if !Arc::ptr_eq(&token, &outcome.work.token) {
            return Err(Error::Forbidden);
        }
        self.finish_action(ctx, cb, outcome).await
    }

    async fn finish_action(
        &self,
        ctx: &Context,
        cb: &Callback,
        result: AdminResult,
    ) -> Result<Response> {
        let AdminResult {
            work:
                Work {
                    mut tx,
                    actor,
                    keys,
                    ..
                },
            changes,
            message,
            response,
        } = result;
        if cb.writable {
            let mut values = Fields::new();
            for (field, value) in changes {
                // A standalone editor uses the model's storage fields with
                // its own declared input directions and active refinements.
                let target = M::field(field.name)?;
                if target.column != field.column
                    || target.kind != field.kind
                    || target.kind.is_key()
                    || target.kind == crate::data::Kind::Revision
                    || target.timestamp.is_some()
                    || target.generated.is_some()
                    || target.from_actor
                    || values
                        .insert(self.input_name(target).to_string(), value)
                        .is_some()
                {
                    return Err(Error::Invalid("action assignment"));
                }
            }
            for &(key, version) in &keys {
                let id = M::Id::from_object_id(key)?;
                if values.is_empty() {
                    // Companion writes and queued work still have an audit
                    // target even when the selected record has no new values.
                    self.record_action(
                        &mut tx,
                        &actor,
                        crate::effects::Event {
                            request_id: &ctx.id,
                            actor: actor.id,
                            resource: self.name,
                            id: key,
                            action: cb.slug,
                            fields: &[],
                            revision: version.map(|v| v.get()),
                        },
                        ctx,
                        true,
                        false,
                    )
                    .await?;
                } else {
                    (tx, _) = self
                        .stage_as(
                            tx,
                            ctx,
                            Some(id),
                            Mutation::Staff(cb.slug, &values, version),
                            true,
                            actor.clone(),
                        )
                        .await?;
                }
            }
        }
        let target = self.link(ctx, "admin", "list", None)?;
        tx.commit().await?;
        if let Some(response) = response {
            return Ok(response);
        }
        let summary = message.unwrap_or_else(|| format!("{} · {}", cb.label, keys.len()));
        ctx.state
            .remember(&actor, self.name, &ctx.id, json!({"message":summary}))?;
        Response::redirect(&format!("{target}?result={}", ctx.id))
    }
}
