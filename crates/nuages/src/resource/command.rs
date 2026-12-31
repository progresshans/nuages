//! Every entry point, including admin bulk actions, uses this transaction.
use serde_json::Value;

use super::{Action, Policy, Resource, bind::expected};
use crate::{
    Error, Result,
    data::{ObjectId, RecordKey},
    effects::Event,
    input::{self, Fields},
    web::Context,
};

pub(super) enum Mutation<'a> {
    Create(&'a Fields),
    Signup(&'a Fields),
    Edit(&'a Fields),
    ParentEdit(&'a Fields),
    Child {
        values: &'a Fields,
        via: &'static crate::data::Field,
        parent: ObjectId,
        writes: super::ChildWrites,
        delete: bool,
    },
    ListEdit(&'a Fields, &'a [&'static crate::data::Field]),
    Staff(&'static str, &'a Fields, Option<crate::data::Revision>),
    Delete,
    Transition(Action, &'a Fields),
    #[cfg(feature = "images")]
    Attach(&'a crate::media::Staged),
    #[cfg(feature = "images")]
    Detach,
    #[cfg(feature = "files")]
    Files(super::files::Change<'a>),
}

impl Mutation<'_> {
    #[cfg(any(feature = "images", feature = "files"))]
    fn is_media(&self) -> bool {
        match self {
            #[cfg(feature = "images")]
            Self::Attach(_) | Self::Detach => true,
            #[cfg(feature = "files")]
            Self::Files(_) => true,
            _ => false,
        }
    }

    fn is_edit(&self) -> bool {
        matches!(
            self,
            Self::Edit(_)
                | Self::ParentEdit(_)
                | Self::Child { delete: false, .. }
                | Self::ListEdit(..)
                | Self::Staff(..)
        )
    }
}

pub(super) struct Changed {
    pub id: ObjectId,
    pub data: Value,
    #[cfg(feature = "images")]
    media_changed: bool,
    #[cfg(any(feature = "images", feature = "files"))]
    pub visible_revision: Option<crate::data::Revision>,
}

impl Changed {
    fn unchanged<M: crate::data::Model>(row: &M) -> Self {
        Self {
            id: row.id().object_id(),
            data: Value::Null,
            #[cfg(feature = "images")]
            media_changed: false,
            #[cfg(any(feature = "images", feature = "files"))]
            visible_revision: None,
        }
    }
}

/// Physical cleanup must wait for the transaction containing *all* the
/// mutations. Retirement itself is part of the authorized row change.
#[derive(Default)]
pub(super) struct Retired {
    #[cfg(feature = "images")]
    media: bool,
    #[cfg(feature = "files")]
    files: Vec<(&'static str, ObjectId)>,
}

impl Retired {
    pub(super) fn record(&mut self, _table: &'static str, _change: &Changed, _files: bool) {
        #[cfg(feature = "images")]
        {
            self.media |= _change.media_changed;
        }
        #[cfg(feature = "files")]
        if _files {
            self.files.push((_table, _change.id));
        }
    }

    pub(super) async fn cleanup(self, _ctx: &Context) {
        #[cfg(feature = "images")]
        if self.media
            && let Some(media) = _ctx.state.media.values().next()
            && let Err(e) = media.cleanup().await
        {
            tracing::warn!(code = e.code(), "retired media cleanup deferred");
        }
        #[cfg(feature = "files")]
        if let Some(files) = &_ctx.state.files {
            for (table, id) in self.files {
                if let Err(error) = files.cleanup(Some((table, &id.to_string()))).await {
                    tracing::warn!(code = error.code(), "retired attachment cleanup deferred");
                }
            }
        }
    }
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
        ctx.require_user()?;
        #[cfg(not(feature = "files"))]
        let cleanup_files = false;
        #[cfg(feature = "files")]
        let cleanup_files = matches!(mutation, Mutation::Files(_) | Mutation::Delete);
        let tx = ctx.state.transaction().await?;
        let (tx, result) = self.stage(tx, ctx, id, mutation, admin).await?;
        tx.commit().await?;
        let mut retired = Retired::default();
        retired.record(M::TABLE, &result, cleanup_files);
        retired.cleanup(ctx).await;
        Ok(result)
    }

    /// Stage one complete authorized change without owning the commit. A
    /// failed step drops the transaction and every previously staged effect.
    pub(super) async fn stage(
        &self,
        mut tx: crate::data::Transaction,
        ctx: &Context,
        id: Option<M::Id>,
        mutation: Mutation<'_>,
        admin: bool,
    ) -> Result<(crate::data::Transaction, Changed)> {
        if self.read_only {
            return Err(Error::Method);
        }
        ctx.require_user()?;
        let actor = self.authorize_write(ctx, &mut tx).await?;
        if admin && !self.manages(Some(&actor)) {
            return Err(Error::Forbidden);
        }
        self.stage_as(tx, ctx, id, mutation, admin, actor).await
    }

    pub(crate) fn validate_signup_profile(&self, form: &crate::Form) -> Result<()> {
        let invalid = |reason: &str| Error::Schema(format!("{}: {reason}", self.name));
        let mut owners = M::FIELDS.iter().filter(|f| f.from_actor);
        if self.read_only
            || self.organization.is_some()
            || M::SCOPE.is_some()
            || !owners
                .next()
                .is_some_and(|f| f.unique && !f.nullable && f.kind.is_ref())
            || owners.next().is_some()
        {
            return Err(invalid(
                "signup needs a writable unscoped profile with one unique non-null from_actor reference",
            ));
        }
        if self
            .rules
            .inputs(true)
            .is_some_and(crate::Form::has_required_inputs)
        {
            return Err(invalid(
                "signup cannot provide additional required create controls",
            ));
        }
        for input in &form.fields {
            let f = &input.field;
            if !M::FIELDS.iter().any(|column| {
                self.input_name(column) == f.name
                    && !column.from_actor
                    && !column.kind.is_ref()
                    && self.includes(column)
                    && self.readable(column) == f.readable
                    && self.rules.options(column).writable(column, true)
                    && column.kind == f.kind
                    && (!f.nullable || column.nullable)
            }) {
                return Err(invalid(&format!(
                    "{} must name a writable scalar profile input",
                    f.name
                )));
            }
        }
        for f in M::FIELDS {
            let options = self.rules.options(f);
            if !f.from_actor
                && options.writable(f, true)
                && (f.required_on_create() || options.required(true))
                && !form.requires(self.input_name(f))
            {
                return Err(invalid(&format!(
                    "missing required profile field {}",
                    self.input_name(f)
                )));
            }
        }
        Ok(())
    }

    /// The newly inserted account, not a session that happened to be present
    /// during registration, supplies the identity for this one create.
    pub(crate) async fn stage_signup(
        &self,
        tx: crate::data::Transaction,
        ctx: &Context,
        actor: &crate::auth::Actor,
        input: &Fields,
    ) -> Result<crate::data::Transaction> {
        if self.read_only || self.organization.is_some() || M::SCOPE.is_some() {
            return Err(Error::Forbidden);
        }
        self.stage_as(tx, ctx, None, Mutation::Signup(input), false, actor.clone())
            .await
            .map(|(tx, _)| tx)
    }

    async fn check_periods(
        &self,
        tx: &mut crate::data::Transaction,
        actor: &crate::auth::Actor,
        row: &M,
        prior: Option<&M>,
    ) -> Result<()> {
        if M::PERIODS.is_empty() {
            return Ok(());
        }
        let access = Self::access(Some(actor), Some(row));
        self.key_query(Some(actor))?
            .validate_periods(tx.connection_mut(), row, prior, |field, calendar| {
                if M::ROW_ACCESS.is_some()
                    || [field, calendar].into_iter().any(|f| {
                        !access.permits(f)
                            || !self.model_scalar(f)
                            || super::mask::affects::<M, Site>(f)
                    })
                {
                    return Err(Error::Forbidden);
                }
                Ok(self.input_name(field))
            })
            .await
    }

    pub(super) async fn stage_as(
        &self,
        mut tx: crate::data::Transaction,
        ctx: &Context,
        id: Option<M::Id>,
        mutation: Mutation<'_>,
        admin: bool,
        actor: crate::auth::Actor,
    ) -> Result<(crate::data::Transaction, Changed)> {
        let query = self.key_query(Some(&actor))?;
        #[cfg(feature = "images")]
        let mut media_changed = matches!(mutation, Mutation::Attach(_) | Mutation::Detach);
        #[cfg(any(feature = "images", feature = "files"))]
        let mut disclose_media = false;
        let signup = matches!(mutation, Mutation::Signup(_));
        let staff = matches!(mutation, Mutation::Staff(..));
        let audit = staff || self.audited();
        // Narrow the write response after policy and revision checks. An
        // inline child or file operation has its own output contract.
        use super::responses::Operation as Output;
        let columns = if admin || ctx.form {
            None
        } else {
            match &mutation {
                Mutation::Create(_) => self.responses.columns(Output::Create),
                Mutation::Edit(_) | Mutation::ParentEdit(_) => {
                    self.responses.columns(Output::Update)
                }
                Mutation::Transition(..) => self.responses.columns(Output::Detail),
                _ => None,
            }
        };
        let (key, action, fields, rev, deleted, notify) = match mutation {
            Mutation::Create(input) | Mutation::Signup(input) => {
                if !self.can_create(Some(&actor)) {
                    return Err(Error::Forbidden);
                }
                // A signup Form already normalized browser controls into wire values.
                let html = ctx.form && !signup;
                let values = self.bind(&actor, None, input, html)?;
                self.check_relations(tx.connection_mut(), &actor, &values)
                    .await?;
                let fields = values
                    .changes
                    .iter()
                    .map(|v| v.field().name)
                    .collect::<Vec<_>>();
                let row;
                (tx, row) = self.writers.write(tx, &actor, values, None).await?;
                self.check_periods(&mut tx, &actor, &row, None).await?;
                (
                    row.id(),
                    "create",
                    fields,
                    row.revision(),
                    false,
                    self.writers.notify_create,
                )
            }
            _ => {
                let id = id.ok_or(Error::Invalid("id"))?;
                let child = match mutation {
                    Mutation::Child { via, parent, .. } => Some((via, parent)),
                    _ => None,
                };
                let query = if let Some((via, parent)) = child {
                    if !self
                        .parent_allowed(tx.connection_mut(), &actor, via, parent, true)
                        .await?
                    {
                        return Err(Error::NotFound);
                    }
                    query.filter_expr(crate::data::Filter::eq(via, parent.to_string().into())?)
                } else {
                    query
                };
                let current = query.get_for_update(tx.connection_mut(), id).await?;
                #[cfg(any(feature = "images", feature = "files"))]
                if mutation.is_media() {
                    self.media_revision(&current, Some(&actor))?;
                }
                if child.is_some() || matches!(mutation, Mutation::ParentEdit(_)) {
                    let access = Self::access(Some(&actor), Some(&current));
                    if child.is_some_and(|(via, _)| !access.permits(via))
                        || !access.permits(M::field("id")?)
                        || Self::revision().is_none_or(|f| !access.permits(f))
                    {
                        return Err(Error::Forbidden);
                    }
                }
                // A browser submits id/version even when a delete-only
                // row's checkbox is unchecked. Verify the same locked row
                // and delete permission before retaining it. A normal edit
                // may also contain only hidden inputs (unchecked booleans).
                let keep = matches!(mutation,
                    Mutation::Child { values, writes, delete: false, .. }
                        if ctx.form && writes.delete && values.keys().all(|k| k == "version")
                            && (!writes.update || !current.allows(&actor, Action::Edit))
                );
                let action = match mutation {
                    Mutation::Delete | Mutation::Child { delete: true, .. } => Action::Delete,
                    _ if keep => Action::Delete,
                    Mutation::Transition(action, _) => action,
                    _ => Action::Edit,
                };
                if !current.allows(&actor, action) {
                    return Err(Error::Forbidden);
                }
                let mut is_text = ctx.form;
                let incoming = match mutation {
                    #[cfg(feature = "files")]
                    Mutation::Files(change) => {
                        is_text = true;
                        if !ctx.form && matches!(change, super::files::Change::Remove(_)) {
                            &ctx.query
                        } else {
                            &ctx.data
                        }
                    }
                    Mutation::Transition(_, item)
                    | Mutation::Child { values: item, .. }
                    | Mutation::ParentEdit(item)
                    | Mutation::Edit(item)
                    | Mutation::ListEdit(item, _)
                    | Mutation::Staff(_, item, _) => item,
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
                    #[cfg(feature = "files")]
                    if matches!(mutation, Mutation::Files(_)) {
                        return "version";
                    }
                    if ctx.form { "version" } else { field.name }
                });
                if let Mutation::Child {
                    via,
                    writes,
                    delete: true,
                    ..
                } = mutation
                    && ctx.form
                {
                    // Browsers submit ordinary controls alongside a checked
                    // delete box. Ignore values, never hidden or unknown keys.
                    let controls = if writes.update && current.allows(&actor, Action::Edit) {
                        self.form_fields(&actor, Some(&current))
                    } else {
                        vec![]
                    };
                    if incoming.keys().any(|key| {
                        key != "version"
                            && (key == self.input_name(via)
                                || !controls
                                    .iter()
                                    .any(|f| f["name"] == *key || f["blank_name"] == *key))
                    }) {
                        return Err(Error::Forbidden);
                    }
                } else if !mutation.is_edit() {
                    input::only(incoming, revision.as_slice())?;
                }
                let version = if let Mutation::Staff(_, _, original) = mutation {
                    original
                } else {
                    expected(incoming, is_text, revision)?
                };
                if version != current.revision() {
                    return Err(Error::StaleVersion);
                }
                if keep {
                    return Ok((tx, Changed::unchanged(&current)));
                }
                if matches!(
                    mutation,
                    Mutation::Delete | Mutation::Child { delete: true, .. }
                ) {
                    #[cfg(feature = "images")]
                    // A row can be deleted through another writable resource
                    // that has no upload endpoints. All local stores share the
                    // attachment ledger, keyed by storage table, not URL name.
                    if let Some(media) = ctx.state.media.values().next() {
                        media_changed = media
                            .detach(tx.connection_mut(), M::TABLE, id.object_id())
                            .await?;
                    }
                    #[cfg(feature = "files")]
                    if let Some(files) = &ctx.state.files {
                        files
                            .retire(tx.connection_mut(), M::TABLE, &id.to_string(), None)
                            .await?;
                    }
                    query.delete_on(tx.connection_mut(), id, version).await?;
                    (id, "delete", vec![], version, true, false)
                } else {
                    let (action_name, submitted, updated, notify) = if mutation.is_edit() {
                        let inputs = if let Mutation::ListEdit(_, columns) = mutation {
                            if !admin
                                || !self.list_editable(
                                    &actor,
                                    Some(&current),
                                    &Self::access(Some(&actor), Some(&current)),
                                )
                            {
                                return Err(Error::Forbidden);
                            }
                            self.bind_selected(
                                &actor,
                                Some(&current),
                                incoming,
                                true,
                                Some(columns),
                            )?
                        } else {
                            self.bind(&actor, Some(&current), incoming, ctx.form && !staff)?
                        };
                        self.check_relations(tx.connection_mut(), &actor, &inputs)
                            .await?;
                        // Only a parent submission may carry a child with
                        // no assignments after blank secrets were retained.
                        if matches!(mutation, Mutation::Child { delete: false, .. })
                            && (ctx.form || !inputs.changes.is_empty())
                            && (inputs.changes.is_empty()
                                || (self.rules.inputs(false).is_none()
                                    && inputs.changes.iter().all(|a| a.unchanged(&current))))
                        {
                            return Ok((tx, Changed::unchanged(&current)));
                        }
                        // A children-only PATCH still advances the parent
                        // revision, runs its writer and records its audit.
                        if inputs.changes.is_empty() && !matches!(mutation, Mutation::ParentEdit(_))
                        {
                            return Err(Error::field("", "empty_change"));
                        }
                        let fields = inputs.changes.iter().map(|v| v.field()).collect::<Vec<_>>();
                        let updated;
                        (tx, updated) = self
                            .writers
                            .write(tx, &actor, inputs, Some((&query, id, version)))
                            .await?;
                        let name = if let Mutation::Staff(slug, ..) = mutation {
                            slug
                        } else {
                            "edit"
                        };
                        (name, fields, updated, self.writers.notify_edit)
                    } else {
                        let (action_name, values, notify) = match mutation {
                            Mutation::Transition(_, _) => {
                                let op = self.operation(action)?;
                                (
                                    action.name(),
                                    (op.apply)(&current)?,
                                    self.notify.contains(&action),
                                )
                            }
                            #[cfg(feature = "images")]
                            Mutation::Attach(file) => {
                                self.media(ctx)?
                                    .attach(tx.connection_mut(), M::TABLE, id.object_id(), file)
                                    .await?;
                                ("cover.set", vec![], false)
                            }
                            #[cfg(feature = "images")]
                            Mutation::Detach => {
                                if !self
                                    .media(ctx)?
                                    .detach(tx.connection_mut(), M::TABLE, id.object_id())
                                    .await?
                                {
                                    return Err(Error::NotFound);
                                }
                                ("cover.remove", vec![], false)
                            }
                            #[cfg(feature = "files")]
                            Mutation::Files(change) => {
                                let action = self
                                    .apply_files(ctx, tx.connection_mut(), &current, &actor, change)
                                    .await?;
                                (action, vec![], false)
                            }
                            _ => return Err(Error::Invalid("operation")),
                        };
                        let submitted = values.iter().map(|v| v.field()).collect::<Vec<_>>();
                        let updated = query
                            .update_on(tx.connection_mut(), id, version, values)
                            .await?;
                        if !submitted.is_empty() && self.has_pickers() {
                            self.check_action_choices(
                                tx.connection_mut(),
                                &actor,
                                &submitted,
                                &updated,
                            )
                            .await?;
                        }
                        (action_name, submitted, updated, notify)
                    };
                    // The new revision can change the row mask or the
                    // document's policy. Commit the authorized mutation and
                    // keep its audit, but don't return newly hidden metadata.
                    #[cfg(any(feature = "images", feature = "files"))]
                    if mutation.is_media() {
                        disclose_media =
                            self.visible_identity(&Self::access(Some(&actor), Some(&updated)));
                        #[cfg(feature = "files")]
                        if let Mutation::Files(super::files::Change::Set(batch)) = mutation {
                            disclose_media &= self.batch_visible(&updated, &actor, batch)?;
                        }
                    }
                    self.check_periods(&mut tx, &actor, &updated, Some(&current))
                        .await?;
                    // Compare the locked row against the actual stored values,
                    // including when a browser submits every control.
                    let mut fields = Vec::new();
                    if audit {
                        for field in submitted {
                            if current.value(field) != updated.value(field) {
                                fields.push(field.name);
                            }
                        }
                        #[cfg(feature = "images")]
                        if media_changed {
                            fields.push("cover");
                        }
                        #[cfg(feature = "files")]
                        if matches!(mutation, Mutation::Files(_)) {
                            fields.push("files");
                        }
                    }
                    (id, action_name, fields, updated.revision(), false, notify)
                }
            }
        };
        #[cfg(feature = "cache")]
        if let Some(owner) = &self.standalone {
            (owner.invalidate)(&mut tx);
        } else {
            tx.cache_changed::<M>();
        }
        self.record_action(
            &mut tx,
            &actor,
            Event {
                request_id: &ctx.id,
                actor: actor.id,
                resource: self.name,
                id: key.object_id(),
                action,
                fields: &fields,
                revision: rev.map(|n| n.get()),
            },
            ctx,
            audit,
            notify,
        )
        .await?;
        // A transition may legitimately move the item out of the writer's
        // read scope. Never undo it or expose the post-transition values.
        // Registration returns only the account. No profile projection is
        // needed after the writer, required audit and effects have succeeded.
        let data = if deleted || signup || staff {
            Value::Null
        } else {
            match self
                .after_write(tx.connection_mut(), &actor, key, columns)
                .await
            {
                Ok(value) => value,
                Err(Error::NotFound) => Value::Null,
                Err(other) => return Err(other),
            }
        };
        Ok((
            tx,
            Changed {
                #[cfg(feature = "images")]
                media_changed,
                id: key.object_id(),
                #[cfg(any(feature = "images", feature = "files"))]
                visible_revision: rev.filter(|_| disclose_media && !data.is_null()),
                data,
            },
        ))
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) async fn record_action(
        &self,
        tx: &mut crate::data::Transaction,
        actor: &crate::auth::Actor,
        event: Event<'_>,
        ctx: &Context,
        audit: bool,
        notify: bool,
    ) -> Result<()> {
        let scope = ctx.state.audit_scope(tx.organization());
        event
            .record(tx.connection_mut(), audit, notify, scope)
            .await?;
        for &(operation, task) in &self.tasks {
            if operation.name() == event.action {
                let input = crate::tasks::TaskInput::Resource {
                    resource: self.name.into(),
                    action: event.action.into(),
                    object: event.id,
                    revision: event
                        .revision
                        .ok_or(Error::Invalid("task requires revision"))?,
                };
                ctx.state
                    .tasks
                    .enqueue::<M>(tx, task, actor, &ctx.id, input)
                    .await?;
            }
        }
        Ok(())
    }
}
