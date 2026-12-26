use super::*;

pub(super) struct Children<M, Site> {
    pub(super) name: &'static str,
    pub(super) via: &'static Field,
    pub(super) resource: Arc<Resource<M, Site>>,
    pub(super) extra: usize,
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
        let extra = if allow_add { self.extra } else { 0 };
        if rows.len() - existing > extra {
            return Err(Error::Forbidden);
        }
        let slots = existing
            .checked_add(extra)
            .ok_or(Error::Invalid("inline page"))?;
        if rows.last_key_value().is_some_and(|(&i, _)| i >= slots) {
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
        let mut controls = self.resource.form_fields(actor, row);
        let parent = self.resource.input_name(self.via);
        controls.retain(|f| f["name"] != parent);
        controls
    }

    fn can_edit(&self, actor: &Actor, row: &M) -> Result<bool> {
        let fields = Resource::<M, Site>::access(Some(actor), Some(row));
        Ok(row.allows(actor, Action::Edit)
            && fields.permits(self.via)
            && fields.permits(M::field("id")?)
            && fields.permits(Resource::<M, Site>::revision().ok_or(Error::Internal)?))
    }

    fn can_add(&self, actor: &Actor) -> bool {
        self.resource.can_create(Some(actor))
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
        if let Some(issue) = issue.filter(|e| e.row == Some((self.name, index))) {
            out["errors"] = match &issue.error {
                Error::Validation(_) => response::fields(&issue.error, ctx.ko),
                e => json!([{"path":[],"code":e.code()}]),
            };
        }
        out
    }

    async fn admit(&self, tx: &mut Transaction, ctx: &Context) -> Result<Actor> {
        let mut actor = ctx.require_user()?.clone();
        // A child's membership declaration may narrow the role even when
        // the organization key is identical.
        if let Some(org) = &self.resource.organization {
            org.admit(tx, &mut actor, ctx.param("org")?).await?;
        }
        if !self.resource.admin_allows(Some(&actor)) {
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
    ) -> Result<Value> {
        let r = &self.resource;
        let actor = self.admit(tx, ctx).await?;
        if !r.manages(Some(&actor)) {
            return Err(Error::Forbidden);
        }
        let mut forms = vec![];
        let mut more = false;
        let allow_add = self.can_add(&actor);
        let slots = draft.map(|rows| self.slots(rows, allow_add)).transpose()?;
        let mut existing = BTreeMap::new();
        let mut order = vec![];
        if let Some(parent) = parent {
            let db = tx.connection_mut();
            if !r
                .parent_allowed(db, &actor, self.via, parent, false)
                .await?
            {
                return Err(Error::NotFound);
            }
            let query = r
                .query(Some(&actor))?
                .filter(Filter::eq(self.via, parent.to_string().into())?);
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
                            .filter(key.is_in(chunk.iter().copied()))
                            .all(db)
                            .await?,
                    );
                }
                items
            } else {
                let page = query.page(db, 1, r.size).await?;
                more = page.has_next;
                page.items
            };
            for row in items {
                if self.can_edit(&actor, &row)? && !self.controls(&actor, Some(&row)).is_empty() {
                    let key = row.id().object_id();
                    order.push(key);
                    existing.insert(key, row);
                }
            }
        }
        if let (Some(draft), Some(slots)) = (draft, slots) {
            let mut seen = BTreeSet::new();
            for index in 0..slots {
                let values = draft.get(&index);
                let key = values.map(Self::key).transpose()?.flatten();
                let row = if let Some(key) = key {
                    if !seen.insert(key.object_id()) {
                        return Err(Error::Invalid("duplicate inline row"));
                    }
                    Some(existing.get(&key.object_id()).ok_or(Error::NotFound)?)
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
                for _ in 0..self.extra {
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
        if more {
            group["more_url"] = r.link(ctx, "admin", "list", None)?.into();
        }
        Ok(group)
    }

    async fn write(
        &self,
        mut tx: Transaction,
        ctx: &Context,
        parent: ObjectId,
        submitted: Rows,
    ) -> std::result::Result<Transaction, Issue> {
        let r = &self.resource;
        let actor = r.authorize_write(ctx, &mut tx).await?;
        if !r.manages(Some(&actor)) {
            return Err(Error::Forbidden.into());
        }
        let parent_field = r.input_name(self.via);
        let mut ordered = vec![];
        let mut seen = BTreeSet::new();
        self.slots(&submitted, self.can_add(&actor))?;
        for (index, mut values) in submitted {
            let key = Self::key(&values)?;
            values.remove("id");
            if values.contains_key(parent_field)
                || values.contains_key(&format!("{parent_field}:q"))
            {
                return Err(Error::Forbidden.into());
            }
            if let Some(id) = key {
                if !seen.insert(id.object_id()) {
                    return Err(Error::Invalid("duplicate inline row").into());
                }
            } else {
                if values.contains_key("version") {
                    return Err(Error::Forbidden.into());
                }
                // Empty extra rows are not insert commands. First check every
                // submitted name, even for a field whose value is empty.
                let fields = self.controls(&actor, None);
                if values.keys().any(|k| {
                    !fields
                        .iter()
                        .any(|f| f["name"] == *k || f["blank_name"] == *k)
                }) {
                    return Err(Error::Forbidden.into());
                }
                if values.iter().all(|(name, value)| {
                    if name.ends_with(":blank") {
                        value == "null"
                    } else {
                        value == ""
                            || value
                                .as_array()
                                .is_some_and(|parts| parts.iter().all(|part| part == ""))
                    }
                }) {
                    continue;
                }
                values.insert(parent_field.into(), parent.to_string().into());
            }
            ordered.push((key, index, values));
        }
        ordered.sort_by_key(|(key, _, _)| key.map(|id| id.object_id()));
        for (id, index, values) in ordered {
            let mutation = if id.is_some() {
                Mutation::InlineEdit(&values, self.via, parent)
            } else {
                Mutation::Create(&values)
            };
            let result = r.stage(tx, ctx, id, mutation, true).await;
            tx = result
                .map_err(|error| Issue {
                    error,
                    row: Some((self.name, index)),
                })?
                .0;
        }
        Ok(tx)
    }
}

impl<M: Policy<Site>, Site: 'static> Group for Children<M, Site> {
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
    fn list_link<'a>(
        &'a self,
        tx: &'a mut Transaction,
        ctx: &'a Context,
    ) -> FormFuture<'a, Result<Option<Value>>> {
        Box::pin(async move {
            let Some(label) = self.resource.admin.as_ref().and_then(|a| a.label) else {
                return Ok(None);
            };
            match self.admit(tx, ctx).await {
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
    ) -> FormFuture<'a, Result<Value>> {
        Box::pin(async move {
            match self.read(tx, ctx, parent, draft, issue).await {
                Err(Error::Forbidden | Error::NotFound) if draft.is_none() => Ok(Value::Null),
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
    ) -> FormFuture<'a, std::result::Result<Transaction, Issue>> {
        Box::pin(self.write(tx, ctx, parent, submitted))
    }
}
