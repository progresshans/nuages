//! Inline declarations mount the real child resource exactly once. Parent
//! forms share its policy, schema, routes and writer with the standalone desk.
use super::{
    Action, Admin, Context, Policy, Resource,
    command::{Changed, Mutation},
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

impl From<Error> for Issue {
    fn from(error: Error) -> Self {
        Self { error, row: None }
    }
}

pub(super) trait Group: Send + Sync {
    fn name(&self) -> &'static str;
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
    ) -> FormFuture<'a, Result<Value>>;
    fn stage<'a>(
        &'a self,
        tx: Transaction,
        ctx: &'a Context,
        parent: ObjectId,
        submitted: Rows,
    ) -> FormFuture<'a, std::result::Result<Transaction, Issue>>;
}

fn scope<M: Model>() -> Result<Option<&'static str>> {
    Ok(M::SCOPE.map(M::field).transpose()?.and_then(|f| f.target))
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
            if !child.admin_writable()
                || Resource::<C, S>::revision().is_none_or(|rev| !child.readable(rev))
                || scope::<C>()? != root
            {
                return Err(fail(
                    "the child needs a versioned writable admin with the same organization scope",
                ));
            }
            if child
                .admin
                .as_ref()
                .is_some_and(|admin| !admin.inline_plans.is_empty())
                || child.pickers().len() > usize::from(child.has_picker(via))
            {
                return Err(fail(
                    "nested inline groups and additional child pickers need a separate form",
                ));
            }
            let resource = child.install_shared(registry)?;
            Ok(Box::new(child::Children {
                name,
                via,
                resource,
                extra,
            }))
        });
        self.inline_plans.push(Plan { name, mount });
        self
    }
}

struct Draft {
    parent: Fields,
    groups: BTreeMap<&'static str, Rows>,
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn mount_inlines(&mut self, registry: &mut Registry) -> Result<()> {
        if self
            .admin
            .as_ref()
            .is_none_or(|a| a.inline_plans.is_empty())
        {
            return Ok(());
        }
        if !self.admin_writable() || Self::revision().is_none_or(|r| !self.readable(r)) {
            return Err(Error::Schema(format!(
                "{}: inline editing needs a versioned writable parent admin",
                self.name
            )));
        }
        let mut names = BTreeSet::new();
        let admin = self.admin.as_mut().ok_or(Error::Internal)?;
        for plan in std::mem::take(&mut admin.inline_plans) {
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
            admin.inlines.push((plan.mount)(registry, scope::<M>()?)?);
        }
        Ok(())
    }

    pub(super) fn inlines(&self) -> &[Box<dyn Group>] {
        self.admin
            .as_ref()
            .map(|a| a.inlines.as_slice())
            .unwrap_or_default()
    }

    fn split_form(&self, data: &Fields) -> Result<Draft> {
        let mut parent = Fields::new();
        let mut groups = BTreeMap::<_, Rows>::new();
        for (name, value) in data {
            let Some(path) = name.strip_prefix("inline.") else {
                parent.insert(name.clone(), value.clone());
                continue;
            };
            let (group, path) = path.split_once('.').ok_or(Error::Invalid("inline group"))?;
            let group = self
                .inlines()
                .iter()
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
        // Never grow an array to a client-provided index.
        if groups
            .values()
            .any(|rows| !rows.keys().copied().eq(0..rows.len()))
        {
            return Err(Error::Invalid("inline sequence"));
        }
        Ok(Draft { parent, groups })
    }

    pub(super) async fn submit_inlines(
        &self,
        ctx: &Context,
        id: Option<M::Id>,
    ) -> std::result::Result<Changed, Issue> {
        let mut draft = self.split_form(&ctx.data)?;
        let mutation = if id.is_some() {
            Mutation::Edit(&draft.parent)
        } else {
            Mutation::Create(&draft.parent)
        };
        let tx = ctx.state.transaction().await?;
        let (mut tx, changed) = self.stage(tx, ctx, id, mutation, true).await?;
        for group in self.inlines() {
            if let Some(submitted) = draft.groups.remove(group.name()) {
                tx = group.stage(tx, ctx, changed.id, submitted).await?;
            }
        }
        tx.commit().await?;
        Ok(changed)
    }

    pub(super) async fn inline_fields(
        &self,
        tx: &mut Transaction,
        ctx: &Context,
        id: Option<M::Id>,
        layout: &mut Value,
        issue: Option<&Issue>,
    ) -> Result<()> {
        let draft = self.split_form(&ctx.data)?;
        let mut forms = vec![];
        for group in self.inlines() {
            let output = group
                .render(
                    tx,
                    ctx,
                    id.map(|id| id.object_id()),
                    draft.groups.get(group.name()),
                    issue,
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
