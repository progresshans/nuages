//! One parent command stages all authorized rows and their effects. Inline
//! groups retain their admin-only surface. Declared children additionally
//! accept page forms and JSON arrays on the parent's create/update routes.
use super::{
    Action, Admin, Context, Policy, Resource,
    command::{Changed, Mutation, Retired},
};
use crate::{
    Error, Result,
    app::Registry,
    auth::Actor,
    data::{Column, Field, Filter, Model, ObjectId, RecordKey, Relation, Store, Transaction},
    input::Fields,
    web::response,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::Arc,
};

mod child;

/// Operations enabled on a parent's child rows. Each operation also needs
/// the child policy's permission. Omitted rows are always preserved.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChildWrites {
    pub(crate) create: bool,
    pub(crate) update: bool,
    pub(crate) delete: bool,
    extra: Option<usize>,
    pub(crate) max_rows: Option<usize>,
}

impl ChildWrites {
    /// Start with all operations disabled. Enable at least one.
    pub fn new() -> Self {
        Self::default()
    }

    /// Permit a new row, with the parent key supplied by the server.
    pub fn create(mut self) -> Self {
        self.create = true;
        self
    }

    /// Permit updates of identified, versioned rows of this parent.
    pub fn update(mut self) -> Self {
        self.update = true;
        self
    }

    /// Permit explicit deletion by id and version with a true delete flag.
    pub fn delete(mut self) -> Self {
        self.delete = true;
        self
    }

    /// Blank HTML rows for additions (one by default when create is enabled).
    pub fn extra(mut self, count: usize) -> Self {
        self.extra = Some(count);
        self
    }

    /// Limit submitted rows per group, including blank HTML slots. By default
    /// HTML uses the child's page size plus extras and JSON uses the request
    /// body budget. This is not a limit on the number of stored children.
    pub fn max_rows(mut self, count: usize) -> Self {
        self.max_rows = Some(count);
        self
    }

    fn extras(self) -> usize {
        self.extra.unwrap_or(usize::from(self.create))
    }
}

type Mount = Box<dyn FnOnce(&mut Registry, Option<&str>) -> Result<Box<dyn Group>> + Send + Sync>;

pub(super) struct Plan {
    name: &'static str,
    mount: Mount,
}

type Rows = BTreeMap<usize, Fields>;
type FormFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type Position = (&'static str, usize);

pub(super) struct Issue {
    pub error: Error,
    pub row: Option<Position>,
}

impl Issue {
    fn at(name: &'static str, index: usize, error: Error) -> Self {
        Self {
            error,
            row: Some((name, index)),
        }
    }

    // HTML rebinds each error inside its own row. JSON returns an absolute
    // path, using the submitted position even when writes were reordered.
    pub(super) fn into_error(mut self) -> Error {
        if let (Some((group, index)), Error::Validation(errors)) = (self.row, &mut self.error) {
            for error in errors {
                error
                    .path
                    .splice(0..0, [group.to_owned(), index.to_string()]);
            }
        }
        self.error
    }
}

impl From<Error> for Issue {
    fn from(error: Error) -> Self {
        Self { error, row: None }
    }
}

pub(super) trait Group: Send + Sync {
    fn name(&self) -> &'static str;
    #[cfg(feature = "i18n")]
    fn resource_name(&self) -> &'static str;
    fn admin_only(&self) -> bool;
    fn writes(&self) -> ChildWrites;
    fn contract(&self) -> crate::spec::Children;
    fn repeated(&self, repeated: &mut crate::forms::Repeated);
    fn list_link<'a>(
        &'a self,
        tx: &'a mut Transaction,
        ctx: &'a Context,
    ) -> FormFuture<'a, Result<Option<Value>>>;
    fn render<'a>(
        &'a self,
        tx: &'a mut Transaction,
        ctx: &'a Context,
        parent: Option<ObjectId>,
        draft: Option<&'a Rows>,
        issue: Option<&'a Issue>,
        admin: bool,
    ) -> FormFuture<'a, Result<Value>>;
    fn stage<'a>(
        &'a self,
        tx: Transaction,
        ctx: &'a Context,
        parent: ObjectId,
        submitted: Rows,
        admin: bool,
        retired: &'a mut Retired,
    ) -> FormFuture<'a, std::result::Result<Transaction, Issue>>;
}

fn scope<M: Model>() -> Result<Option<&'static str>> {
    Ok(M::SCOPE.map(M::field).transpose()?.and_then(|f| f.target))
}

fn plan<M: Model, C: Policy<S>, S: 'static>(
    name: &'static str,
    via: Column<C, impl Relation<M> + Store + 'static>,
    mut child: Resource<C, S>,
    writes: ChildWrites,
    admin_only: bool,
) -> Plan {
    let valid = via.references::<M>();
    let via = via.field();
    let mount: Mount = Box::new(move |registry, root| {
        let options = child.rules.options(via);
        let fail = |reason: &str| Error::Schema(format!("{}.{name}: {reason}", M::NAME));
        if !valid
            || via.nullable
            || via.from_actor
            || Some(via.name) == C::SCOPE
            || !child.readable(via)
            || !options.writable(via, true)
            || options.writable(via, false)
        {
            return Err(fail(
                "choose a required readable create-only parent reference",
            ));
        }
        if child.read_only
            || (admin_only && !child.admin_writable())
            || Resource::<C, S>::revision().is_none_or(|rev| !child.readable(rev))
            || scope::<C>()? != root
        {
            return Err(fail(
                "choose a versioned writable child with the same organization scope, and a writable admin for admin inlines",
            ));
        }
        if !child.child_plans.is_empty()
            || child
                .admin
                .as_ref()
                .is_some_and(|admin| !admin.inline_plans.is_empty())
            || child.pickers().count() > usize::from(child.has_picker(via))
        {
            return Err(fail(
                "nested child groups and additional child pickers need a separate form",
            ));
        }
        if !writes.create && !writes.update && !writes.delete
            || !writes.create && writes.extras() != 0
            || writes
                .max_rows
                .is_some_and(|n| n == 0 || n < writes.extras())
            || writes.extras().checked_add(child.size as usize).is_none()
        {
            return Err(fail("choose child operations and compatible row counts"));
        }
        if !admin_only && child.reserved_name("delete") {
            return Err(fail("delete is reserved for child removal"));
        }
        // A child declaration need not expose any direct write endpoint.
        child.child_only = child.admin.is_none() && child.pages.is_none() && child.api.is_none();
        let resource = child.install_shared(registry)?;
        Ok(Box::new(child::Children {
            name,
            via,
            resource,
            writes,
            admin_only,
        }))
    });
    Plan { name, mount }
}

impl<M: Model> Admin<M> {
    /// Mount the child resource, including its own routes. The parent key
    /// is server-supplied. Each child must have a revision and a required
    /// create-only reference. `extra` is the number of blank add forms.
    pub fn inline<C: Policy<S>, S: 'static>(
        mut self,
        name: &'static str,
        via: Column<C, impl Relation<M> + Store + 'static>,
        child: Resource<C, S>,
        extra: usize,
    ) -> Self {
        let writes = ChildWrites::new().create().update().extra(extra);
        self.inline_plans
            .push(plan::<M, C, S>(name, via, child, writes, true));
        self
    }
}

struct Draft {
    parent: Fields,
    groups: BTreeMap<&'static str, Rows>,
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Edit one level of related rows in the parent's transaction. Pass a
    /// required, readable, create-only child reference to this parent. Both
    /// models must be versioned and share an organization scope. The child
    /// may also expose its own routes. An admin submission additionally
    /// requires a writable child admin and its management permission.
    ///
    /// JSON uses a named array alongside parent fields. Supply an object
    /// without an id to create, or a string id and the declared revision
    /// to update. Use only the id, revision and `"delete": true` to delete.
    /// HTML uses `inline.<name>.<index>.<field>` with id/version controls.
    /// The parent response does not implicitly expose the children.
    pub fn children<C: Policy<S>, S: 'static>(
        mut self,
        name: &'static str,
        via: Column<C, impl Relation<M> + Store + 'static>,
        child: Resource<C, S>,
        writes: ChildWrites,
    ) -> Self {
        self.child_plans
            .push(plan::<M, C, S>(name, via, child, writes, false));
        self
    }

    fn reserved_name(&self, name: &str) -> bool {
        M::FIELDS
            .iter()
            .any(|f| self.input_name(f) == name || self.rules.name(f) == name)
            || self.rules.computed_texts().any(|(key, _)| key == name)
            || [true, false]
                .into_iter()
                .any(|create| self.rules.inputs(create).is_some_and(|f| f.accepts(name)))
    }

    pub(super) fn mount_inlines(&mut self, registry: &mut Registry) -> Result<()> {
        let admin = self
            .admin
            .as_mut()
            .map(|a| std::mem::take(&mut a.inline_plans))
            .unwrap_or_default();
        if self.child_plans.is_empty() && admin.is_empty() {
            return Ok(());
        }
        if self.read_only
            || (!admin.is_empty() && !self.admin_writable())
            || Self::revision().is_none_or(|r| !self.readable(r))
        {
            return Err(Error::Schema(format!(
                "{}: child editing needs a versioned writable parent",
                self.name
            )));
        }
        let mut names = BTreeSet::new();
        let mut plans = std::mem::take(&mut self.child_plans);
        if plans.iter().any(|plan| self.reserved_name(plan.name)) {
            return Err(Error::Schema(format!(
                "{}: child group conflicts with a field",
                self.name
            )));
        }
        plans.extend(admin);
        for plan in plans {
            if plan.name.is_empty()
                || !plan
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || !names.insert(plan.name)
            {
                return Err(Error::Schema(format!(
                    "{}: invalid or duplicate inline group",
                    self.name
                )));
            }
            self.children.push((plan.mount)(registry, scope::<M>()?)?);
        }
        Ok(())
    }

    pub(super) fn inlines(&self, admin: bool) -> impl Iterator<Item = &dyn Group> {
        self.children
            .iter()
            .map(Box::as_ref)
            .filter(move |g| admin || !g.admin_only())
    }

    fn split_form(&self, data: &Fields, admin: bool) -> Result<Draft> {
        let mut parent = Fields::new();
        let mut groups = BTreeMap::<_, Rows>::new();
        for (name, value) in data {
            let Some(path) = name.strip_prefix("inline.") else {
                parent.insert(name.clone(), value.clone());
                continue;
            };
            let (group, path) = path.split_once('.').ok_or(Error::Invalid("inline group"))?;
            let group = self
                .inlines(admin)
                .find(|g| g.name() == group)
                .ok_or(Error::Forbidden)?;
            let (slot, field) = path.split_once('.').ok_or(Error::Invalid("inline field"))?;
            let index = slot
                .parse::<usize>()
                .map_err(|_| Error::Invalid("inline index"))?;
            if slot != index.to_string() || field.is_empty() || field.contains('.') {
                return Err(Error::Invalid("inline input"));
            }
            groups
                .entry(group.name())
                .or_default()
                .entry(index)
                .or_default()
                .insert(field.to_owned(), value.clone());
        }
        Ok(Draft { parent, groups })
    }

    fn split_json(&self, data: &Fields, creating: bool) -> std::result::Result<Draft, Issue> {
        let mut parent = data.clone();
        let mut groups = BTreeMap::new();
        for group in self.inlines(false) {
            let name = group.name();
            let Some(value) = parent.remove(name) else {
                continue;
            };
            let Value::Array(rows) = value else {
                return Err(Error::field(name, "invalid_type").into());
            };
            if creating && !group.writes().create {
                return Err(Error::Forbidden.into());
            }
            if group.writes().max_rows.is_some_and(|n| rows.len() > n) {
                return Err(Error::field(name, "too_many_rows").into());
            }
            let mut submitted = Rows::new();
            for (index, row) in rows.into_iter().enumerate() {
                let Value::Object(fields) = row else {
                    return Err(Issue::at(name, index, Error::field("", "invalid_type")));
                };
                if creating && fields.contains_key("id") {
                    return Err(Error::Forbidden.into());
                }
                submitted.insert(index, fields);
            }
            if !submitted.is_empty() {
                groups.insert(name, submitted);
            }
        }
        Ok(Draft { parent, groups })
    }

    pub(super) async fn submit_inlines(
        &self,
        ctx: &Context,
        id: Option<M::Id>,
        admin: bool,
    ) -> std::result::Result<Changed, Issue> {
        ctx.require_user()?;
        let mut draft = if ctx.form {
            self.split_form(&ctx.data, admin)?
        } else {
            self.split_json(&ctx.data, id.is_none())?
        };
        let mutation = if id.is_none() {
            if draft
                .groups
                .values()
                .flat_map(|rows| rows.values())
                .any(|row| row.contains_key("id"))
            {
                return Err(Error::Forbidden.into());
            }
            Mutation::Create(&draft.parent)
        } else if !draft.groups.is_empty() {
            Mutation::ParentEdit(&draft.parent)
        } else {
            Mutation::Edit(&draft.parent)
        };
        let tx = ctx.state.transaction().await?;
        let (mut tx, changed) = self.stage(tx, ctx, id, mutation, admin).await?;
        let mut retired = Retired::default();
        for group in self.inlines(admin) {
            if let Some(submitted) = draft.groups.remove(group.name()) {
                tx = group
                    .stage(tx, ctx, changed.id, submitted, admin, &mut retired)
                    .await?;
            }
        }
        tx.commit().await?;
        retired.cleanup(ctx).await;
        Ok(changed)
    }

    pub(super) async fn inline_fields(
        &self,
        tx: &mut Transaction,
        ctx: &Context,
        id: Option<M::Id>,
        layout: &mut Value,
        issue: Option<&Issue>,
        admin: bool,
    ) -> Result<()> {
        let draft = self.split_form(&ctx.data, admin)?;
        let mut forms = vec![];
        for group in self.inlines(admin) {
            let output = group
                .render(
                    tx,
                    ctx,
                    id.map(|id| id.object_id()),
                    draft.groups.get(group.name()),
                    issue,
                    admin,
                )
                .await?;
            if !output.is_null() {
                forms.push(output);
            }
        }
        layout["inlines"] = forms.into();
        Ok(())
    }
}
