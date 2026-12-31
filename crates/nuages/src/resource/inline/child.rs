use super::*;

pub(super) struct Children<M, Site> {
    pub(super) name: &'static str,
    pub(super) via: &'static Field,
    pub(super) resource: Arc<Resource<M, Site>>,
    pub(super) writes: ChildWrites,
    pub(super) admin_only: bool,
}

impl<M: Policy<Site>, Site: 'static> Children<M, Site> {
    /// Unchecked HTML checkboxes are absent from the request. A blank
    /// extra row can disappear entirely. Derive the available positions
    /// from submitted identities and declared slots, never the largest
    /// client-supplied index.
    fn slots(&self, rows: &Rows, allow_add: bool) -> Result<usize> {
        let existing = rows.values().filter(|v| v.contains_key("id")).count();
        if existing > self.resource.size as usize {
            return Err(Error::Invalid("inline page"));
        }
        let extra = if allow_add { self.writes.extras() } else { 0 };
        if rows.len() - existing > extra {
            return Err(Error::Forbidden);
        }
        let maximum = self.writes.max_rows.unwrap_or(usize::MAX);
        let slots = (existing + extra).min(maximum);
        // A rejected foreign id is removed during redisplay. Its missing
        // position must not invalidate later authorized controls on retry.
        let limit = if self.admin_only {
            slots
        } else {
            (self.resource.size as usize + extra).min(maximum)
        };
        if rows.len() > slots || rows.last_key_value().is_some_and(|(&i, _)| i >= limit) {
            return Err(Error::Invalid("inline index"));
        }
        Ok(slots)
    }

    fn key(values: &Fields) -> Result<Option<M::Id>> {
        values
            .get("id")
            .map(|id| id.as_str().ok_or(Error::Invalid("inline id"))?.parse())
            .transpose()
    }

    fn controls(&self, actor: &Actor, row: Option<&M>) -> Vec<Value> {
        if row.is_some_and(|m| !self.writes.update || !m.allows(actor, Action::Edit)) {
            return vec![];
        }
        let mut controls = self.resource.form_fields(actor, row);
        let parent = self.resource.input_name(self.via);
        controls.retain(|f| f["name"] != parent);
        controls
    }

    fn visible(&self, actor: &Actor, row: &M) -> Result<bool> {
        let fields = Resource::<M, Site>::access(Some(actor), Some(row));
        Ok(fields.permits(self.via)
            && fields.permits(M::field("id")?)
            && fields.permits(Resource::<M, Site>::revision().ok_or(Error::Internal)?))
    }

    fn can_add(&self, actor: &Actor) -> bool {
        self.writes.create
            && self.resource.can_create(Some(actor))
            && Resource::<M, Site>::access(Some(actor), None).permits_input(self.via, true)
    }

    /// Use the submitted identity, not its position in a newly sorted page.
    /// The original revision is the only one the operator actually reviewed.
    fn form(
        &self,
        actor: &Actor,
        ctx: &Context,
        index: usize,
        row: Option<&M>,
        draft: Option<&Fields>,
        issue: Option<&Issue>,
    ) -> Value {
        let version = match draft {
            Some(values) => values.get("version").cloned().unwrap_or_default(),
            None => json!(row.and_then(Model::revision)),
        };
        let mut out = json!({"index":index,"fields":self.controls(actor,row),"id":row.map(|m|m.id().object_id().to_string()),"version":version,"values":draft});
        if self.writes.delete && row.is_some_and(|m| m.allows(actor, Action::Delete)) {
            out["can_delete"] = true.into();
            out["deleting"] = draft
                .is_some_and(|v| v.get("delete").is_some_and(|v| v == "on"))
                .into();
        }
        if let Some(issue) = issue.filter(|e| e.row == Some((self.name, index))) {
            out["errors"] = match &issue.error {
                Error::Validation(_) => response::fields(&issue.error, ctx.ko),
                e => json!([{"path":[],"code":e.code()}]),
            };
        }
        out
    }

    async fn admit(&self, tx: &mut Transaction, ctx: &Context, admin: bool) -> Result<Actor> {
        let mut actor = ctx.require_user()?.clone();
        // A child's membership declaration may narrow the role even when
        // the organization key is identical.
        if let Some(org) = &self.resource.organization {
            org.admit(tx, &mut actor, ctx.param("org")?).await?;
        }
        if admin && !self.resource.admin_allows(Some(&actor)) {
            return Err(Error::Forbidden);
        }
        Ok(actor)
    }

    async fn read(
        &self,
        tx: &mut Transaction,
        ctx: &Context,
        parent: Option<ObjectId>,
        draft: Option<&Rows>,
        issue: Option<&Issue>,
        admin: bool,
    ) -> Result<Value> {
        let r = &self.resource;
        let actor = self.admit(tx, ctx, admin).await?;
        if admin && !r.manages(Some(&actor)) {
            return Err(Error::Forbidden);
        }
        let mut forms = vec![];
        let mut more = false;
        let embedded = r.standalone.as_ref().is_some_and(|owner| owner.inline_only);
        // Pager links load the same authorized parent. A posted draft
        // always keeps its submitted child ids and versions instead.
        let number = if embedded
            && draft.is_none()
            && ctx
                .query
                .get("inline")
                .is_some_and(|value| value == self.name)
        {
            ctx.page()?
        } else {
            1
        };
        let mut allow_add = self.can_add(&actor);
        // A failed submission still needs its original slots to let the
        // editor correct or clear a draft. The command rechecks the link.
        let candidate = if allow_add
            && draft.is_none()
            && let Some(parent) = parent
        {
            r.parent_candidate(tx.connection_mut(), &actor, self.via, parent)
                .await?
        } else {
            None
        };
        allow_add &= candidate != Some(false);
        let slots = draft.map(|rows| self.slots(rows, allow_add)).transpose()?;
        let mut existing = BTreeMap::new();
        let mut order = vec![];
        if let Some(parent) = parent
            && (self.writes.update || self.writes.delete)
        {
            let db = tx.connection_mut();
            if candidate != Some(true)
                && !r
                    .parent_allowed(db, &actor, self.via, parent, false)
                    .await?
            {
                return Err(Error::NotFound);
            }
            let query = r
                .query(Some(&actor))?
                .filter_expr(Filter::eq(self.via, parent.to_string().into())?);
            let items = if let Some(draft) = draft {
                let key = Column::<M, M::Id>::__new(M::field("id")?);
                let ids = draft
                    .values()
                    .map(Self::key)
                    .collect::<Result<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                let mut items = vec![];
                for chunk in ids.chunks(query.page_key_capacity(db.dialect())?) {
                    items.extend(
                        query
                            .clone()
                            .filter_expr(key.is_in(chunk.iter().copied()))
                            .all_on(db)
                            .await?,
                    );
                }
                items
            } else {
                let limit = self
                    .writes
                    .max_rows
                    .unwrap_or(usize::MAX)
                    .min(r.size as usize);
                // New forms use the child resource's order, unlike draft
                // redisplay which follows the submitted identities above.
                let mut inputs = crate::resource::listing::Inputs::default();
                r.default_order_inputs(false, &mut inputs);
                let page = if let Some(rule) = inputs.row_rule::<M, Site>() {
                    let base = M::fields(Some(&actor));
                    let window = crate::data::ListWindow::page(number, limit as u32)?;
                    query
                        .permitted_page(db, window, &[], |row| {
                            let access = base.with_row(row, Some(&actor), rule);
                            inputs.permits(row, &access).then_some(())
                        })
                        .await?
                        .map(|((row, _), ())| row)
                } else {
                    query.page_on(db, number, limit as u32).await?
                };
                more = page.has_next;
                page.items
            };
            for row in items {
                if self.visible(&actor, &row)?
                    && (self.writes.delete && row.allows(&actor, Action::Delete)
                        || !self.controls(&actor, Some(&row)).is_empty())
                {
                    let key = row.id().object_id();
                    order.push(key);
                    existing.insert(key, row);
                }
            }
        }
        if let (Some(draft), Some(slots)) = (draft, slots) {
            let mut seen = BTreeSet::new();
            let mut indexes = draft.keys().copied().collect::<BTreeSet<_>>();
            for index in 0..slots {
                if indexes.len() == slots {
                    break;
                }
                indexes.insert(index);
            }
            for index in indexes {
                let values = draft.get(&index);
                let key = values.map(Self::key).transpose()?.flatten();
                let row = if let Some(key) = key {
                    if !seen.insert(key.object_id()) {
                        return Err(Error::Invalid("duplicate inline row"));
                    }
                    let Some(row) = existing.get(&key.object_id()) else {
                        // Do not reflect the submitted key, values or any
                        // inaccessible data. Keep the other rows in place.
                        if !self.admin_only && issue.is_some() {
                            forms.push(json!({"index": index, "fields":[], "unavailable":true,
                                "errors":[{"path":[],"code":Error::NotFound.code()}]}));
                            continue;
                        }
                        return Err(Error::NotFound);
                    };
                    Some(row)
                } else {
                    None
                };
                forms.push(self.form(&actor, ctx, index, row, values, issue));
            }
        } else {
            for key in order {
                forms.push(self.form(&actor, ctx, forms.len(), existing.get(&key), None, None));
            }
            if allow_add {
                let room = self.writes.max_rows.unwrap_or(usize::MAX) - forms.len();
                for _ in 0..self.writes.extras().min(room) {
                    forms.push(self.form(&actor, ctx, forms.len(), None, None, None));
                }
            }
        }
        let label = r
            .admin
            .as_ref()
            .and_then(|admin| admin.label)
            .unwrap_or(self.name);
        let mut group = json!({"name":self.name,"label":label,"rows":forms});
        #[cfg(feature = "i18n")]
        {
            group["translation_scope"] = r.name.into();
            if let Some(title) = ctx.locale().lookup(&format!("admin.{}", r.name)) {
                group["label"] = title.into();
            }
        }
        if embedded {
            let link = |page: u32| {
                let page = page.to_string();
                let query = crate::web::encode([("inline", self.name), ("page", page.as_str())]);
                format!("{}?{query}#inline-{}", ctx.path, self.name)
            };
            if number > 1 {
                group["previous_url"] = link(number - 1).into();
            }
            if more && let Some(next) = number.checked_add(1) {
                group["next_url"] = link(next).into();
            }
        } else if more && (admin || r.pages.is_some()) {
            let area = if admin { "admin" } else { "page" };
            group["more_url"] = r.link(ctx, area, "list", None)?.into();
        }
        Ok(group)
    }

    // Only a browser's unused blank forms are optional. Empty objects
    // explicitly supplied by a JSON client go through normal create binding.
    fn blank_extra(&self, actor: &Actor, values: &Fields) -> Result<bool> {
        let fields = self.controls(actor, None);
        if values.keys().any(|k| {
            !fields
                .iter()
                .any(|f| f["name"] == *k || f["blank_name"] == *k)
        }) {
            return Err(Error::Forbidden);
        }
        Ok(values.iter().all(|(name, value)| {
            if name.ends_with(":blank") {
                value == "null"
            } else if let Some(blank) = self
                .resource
                .rules
                .inputs(true)
                .and_then(|form| form.blank_control(name, value))
            {
                blank
            } else {
                value == ""
                    || value.as_str().is_some_and(|v| v.trim().is_empty())
                        && M::FIELDS.iter().any(|f| {
                            self.resource.input_name(f) == name
                                && self.resource.rules.options(f).trims()
                        })
            }
        }))
    }

    async fn write(
        &self,
        mut tx: Transaction,
        ctx: &Context,
        parent: ObjectId,
        submitted: Rows,
        admin: bool,
        retired: &mut Retired,
    ) -> std::result::Result<Transaction, Issue> {
        let r = &self.resource;
        let actor = r.authorize_write(ctx, &mut tx).await?;
        if admin && !r.manages(Some(&actor)) {
            return Err(Error::Forbidden.into());
        }
        let parent_field = r.input_name(self.via);
        let mut ordered = vec![];
        let mut seen = BTreeSet::new();
        if ctx.form {
            self.slots(&submitted, self.can_add(&actor))?;
        }
        for (index, mut values) in submitted {
            let at = |error| Issue::at(self.name, index, error);
            let key = Self::key(&values).map_err(|error| {
                if ctx.form {
                    at(error)
                } else {
                    at(Error::field("id", "invalid_value"))
                }
            })?;
            values.remove("id");
            if values.contains_key(parent_field)
                || values.contains_key(&format!("{parent_field}:q"))
            {
                return Err(Error::Forbidden.into());
            }
            // Legacy inline editors can have a literal field named delete.
            // Only a declared delete operation reserves it as a checkbox.
            let deleting = if self.admin_only && !self.writes.delete {
                false
            } else {
                match values.remove("delete") {
                    None => false,
                    Some(_) if !self.writes.delete || key.is_none() => {
                        return Err(Error::Forbidden.into());
                    }
                    Some(value) if (ctx.form && value == "on") || (!ctx.form && value == true) => {
                        true
                    }
                    Some(_) => return Err(at(Error::field("delete", "invalid_value"))),
                }
            };
            if let Some(id) = key {
                if !deleting
                    && !self.writes.update
                    && !(ctx.form && self.writes.delete && values.keys().all(|k| k == "version"))
                {
                    return Err(Error::Forbidden.into());
                }
                if !seen.insert(id.object_id()) {
                    return Err(at(if ctx.form {
                        Error::Invalid("duplicate inline row")
                    } else {
                        Error::field("id", "duplicate")
                    }));
                }
            } else {
                if !self.can_add(&actor)
                    || values.contains_key(if ctx.form {
                        "version"
                    } else {
                        Resource::<M, Site>::revision().ok_or(Error::Internal)?.name
                    })
                {
                    return Err(Error::Forbidden.into());
                }
                if ctx.form && self.blank_extra(&actor, &values)? {
                    continue;
                }
                values.insert(parent_field.into(), parent.to_string().into());
            }
            ordered.push((key, index, values, deleting));
        }
        ordered.sort_by_key(|(key, ..)| key.map(|id| id.object_id()));
        for (id, index, values, deleting) in ordered {
            let mutation = if id.is_some() {
                Mutation::Child {
                    values: &values,
                    via: self.via,
                    parent,
                    writes: self.writes,
                    delete: deleting,
                }
            } else {
                Mutation::Create(&values)
            };
            let (next, changed) = r
                .stage(tx, ctx, id, mutation, admin)
                .await
                .map_err(|error| Issue::at(self.name, index, error))?;
            if deleting {
                retired.record(M::TABLE, &changed, true);
            }
            tx = next;
        }
        Ok(tx)
    }
}

impl<M: Policy<Site>, Site: 'static> Group for Children<M, Site> {
    fn parent_paging(&self) -> bool {
        self.resource
            .standalone
            .as_ref()
            .is_some_and(|owner| owner.inline_only)
            && (self.writes.update || self.writes.delete)
    }

    fn admin_only(&self) -> bool {
        self.admin_only
    }

    fn writes(&self) -> ChildWrites {
        self.writes
    }

    fn contract(&self) -> crate::spec::Children {
        crate::spec::Children {
            name: self.name,
            parent: self.resource.input_name(self.via),
            fields: self.resource.description(),
            hidden: Resource::<M, Site>::access(None, None).hidden,
            writes: self.writes,
        }
    }

    fn repeated(&self, repeated: &mut crate::forms::Repeated) {
        for create in [true, false] {
            if let Some(form) = self.resource.rules.inputs(create) {
                repeated.include(self.name, form);
            }
        }
    }

    fn name(&self) -> &'static str {
        self.name
    }
    #[cfg(feature = "i18n")]
    fn resource_name(&self) -> &'static str {
        self.resource.name
    }
    fn list_link<'a>(
        &'a self,
        tx: &'a mut Transaction,
        ctx: &'a Context,
    ) -> FormFuture<'a, Result<Option<Value>>> {
        Box::pin(async move {
            let Some(label) = self.resource.admin.as_ref().and_then(|a| a.label) else {
                return Ok(None);
            };
            match self.admit(tx, ctx, true).await {
                Ok(_) => Ok(Some(
                    json!({"label":label,"url":self.resource.link(ctx,"admin","list",None)?}),
                )),
                Err(Error::Forbidden | Error::NotFound) => Ok(None),
                Err(e) => Err(e),
            }
        })
    }
    fn render<'a>(
        &'a self,
        tx: &'a mut Transaction,
        ctx: &'a Context,
        parent: Option<ObjectId>,
        draft: Option<&'a Rows>,
        issue: Option<&'a Issue>,
        admin: bool,
    ) -> FormFuture<'a, Result<Value>> {
        Box::pin(async move {
            match self.read(tx, ctx, parent, draft, issue, admin).await {
                // A hidden child group should not prevent an ordinary
                // parent edit. An explicit request for that group must
                // still report the denial after a grant is revoked.
                Err(Error::Forbidden | Error::NotFound)
                    if draft.is_none()
                        && !ctx
                            .query
                            .get("inline")
                            .is_some_and(|value| value == self.name) =>
                {
                    Ok(Value::Null)
                }
                other => other,
            }
        })
    }
    fn stage<'a>(
        &'a self,
        tx: Transaction,
        ctx: &'a Context,
        parent: ObjectId,
        submitted: Rows,
        admin: bool,
        retired: &'a mut Retired,
    ) -> FormFuture<'a, std::result::Result<Transaction, Issue>> {
        Box::pin(self.write(tx, ctx, parent, submitted, admin, retired))
    }
}
