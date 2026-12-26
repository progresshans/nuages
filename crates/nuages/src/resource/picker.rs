//! Admin selectors are a restriction of the whole resource. Its API and
//! ordinary forms cannot disclose or assign a key rejected by the selector.
use super::{Admin, Context, Policy, Resource, bind::Bound, read::Visible};
use crate::{
    Error, Result,
    app::Registry,
    auth::Actor,
    data::{Column, Field, Model, ObjectId, Ordered, RecordKey, Relation, Store},
    db::Conn,
};
use serde_json::Value;
use std::collections::BTreeSet;

mod form;
mod target;

pub(super) struct Picker {
    field: &'static Field,
    valid: bool,
    choices: Box<dyn target::Choices>,
}

impl<M: Model> Admin<M> {
    /// Offer choices from a named read schema including the key and label.
    /// The target inherits the parent's verified organization. Its own
    /// scope, restrictions and field access still apply. Its page size
    /// controls the number of options returned by each search.
    ///
    /// The same constraints apply to reads, creates and edits on the
    /// enclosing resource's regular pages and JSON routes.
    pub fn relation<T: Policy<Site>, Site: 'static>(
        mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        choices: Resource<T, Site>,
        label: Column<T, impl Ordered<Bound = String>>,
    ) -> Self {
        self.pickers.push(Picker {
            field: via.field(),
            valid: via.references::<T>(),
            choices: Box::new(target::Source {
                resource: choices,
                label: label.field(),
            }),
        });
        self
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn pickers(&self) -> &[Picker] {
        self.admin
            .as_ref()
            .map(|admin| admin.pickers.as_slice())
            .unwrap_or_default()
    }

    pub(super) fn has_picker(&self, field: &Field) -> bool {
        self.pickers()
            .iter()
            .any(|picker| picker.field.name == field.name)
    }

    pub(super) fn register_pickers(
        &self,
        registry: &mut Registry,
        parent: Option<&'static str>,
    ) -> Result<()> {
        let mut seen = BTreeSet::new();
        for picker in self.pickers() {
            let field = picker.field;
            if !picker.valid
                || !seen.insert(field.name)
                || !self.readable(field)
                || field.from_actor
                || !field.related.is_empty()
                || M::SCOPE == Some(field.name)
                || self.is_nested(field)
                || self.order.is_some_and(|order| order.field() == field)
                || matches!(
                    self.rules.name(field),
                    "password" | "password_confirm" | "token"
                )
            {
                return Err(Error::Schema(format!(
                    "{}.{}: choose a distinct readable reference without nested projection or key ordering",
                    self.name, field.name
                )));
            }
            picker.choices.register(registry, parent)?;
        }
        Ok(())
    }

    // Showing an editable link to a parent must respect the child's
    // selector, even if its independent policy has a wider read scope.
    pub(super) async fn parent_allowed(
        &self,
        db: &mut Conn,
        actor: &Actor,
        via: &Field,
        parent: ObjectId,
        locked: bool,
    ) -> Result<bool> {
        let Some(picker) = self.pickers().iter().find(|p| p.field == via) else {
            return self.nested_allowed(db, actor, via, parent, locked).await;
        };
        if locked {
            picker.choices.accepts(db, actor, parent).await
        } else {
            Ok(picker
                .choices
                .labels(db, Some(actor), BTreeSet::from([parent]))
                .await?
                .contains_key(&parent))
        }
    }

    /// Called only after authorization and binding, before executing an
    /// application override or the primary write. The row lock lives until
    /// the same transaction commits or rolls back.
    pub(super) async fn check_relations(
        &self,
        conn: &mut Conn,
        actor: &Actor,
        bound: &Bound<M>,
    ) -> Result<()> {
        for field in self
            .pickers()
            .iter()
            .map(|p| p.field)
            .chain(self.nested.iter().map(|n| n.via))
        {
            let name = self.input_name(field);
            let Some(value) = bound.input.get(name) else {
                continue;
            };
            if value.is_null() {
                continue;
            }
            let id = value.as_str().ok_or(Error::Internal)?.parse()?;
            if !self.parent_allowed(conn, actor, field, id, true).await? {
                return Err(Error::field(name, "invalid_value"));
            }
        }
        Ok(())
    }

    // Like nested reads, load all current targets of one column together.
    // A selector and nested projection cannot share a column.
    pub(super) async fn expand_pickers(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        items: &mut [Visible<M>],
    ) -> Result<()> {
        for picker in self.pickers() {
            let field = picker.field;
            let mut ids = BTreeSet::new();
            let mut owners = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if !Self::access(actor, Some(&item.row)).permits(field) {
                    continue;
                }
                let raw = item.row.value(field);
                if !raw.is_null() {
                    let id: ObjectId = serde_json::from_value(raw).map_err(|_| Error::Storage)?;
                    ids.insert(id);
                    owners.push((index, id));
                }
            }
            if ids.is_empty() {
                continue;
            }
            let labels = picker.choices.labels(conn, actor, ids).await?;
            for (index, key) in owners {
                if let Some(label) = labels.get(&key) {
                    items[index].nested.insert(field.name, label.clone().into());
                }
            }
        }
        Ok(())
    }
}

impl<M: Model> Visible<M> {
    pub(super) fn html<Site: 'static>(
        &self,
        resource: &Resource<M, Site>,
        ctx: &Context,
        columns: Option<&[&Field]>,
    ) -> Value
    where
        M: Policy<Site>,
    {
        let mut output = self.select(resource, ctx.actor(), columns);
        for picker in resource.pickers() {
            let name = resource.rules.name(picker.field);
            if let Some(value) = output.get_mut(name)
                && let Some(label) = self.nested.get(picker.field.name)
            {
                *value = label.clone();
            }
        }
        output
    }
}
