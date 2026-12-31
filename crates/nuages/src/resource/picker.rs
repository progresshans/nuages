//! Related fields share their target policy and assignment rules across
//! browser forms, staff screens and JSON, including API-only applications.
use super::{Admin, Context, Policy, Resource, bind::Bound, read::Visible};
use crate::{
    Error, Result,
    app::Registry,
    auth::Actor,
    data::{Column, Field, Filter, Model, ObjectId, Ordered, RecordKey, Relation, Store},
    db::Conn,
};
use serde_json::Value;
use std::{collections::BTreeSet, sync::Arc};

mod form;
mod target;

/// A nested resource's read projection, optionally paired with its picker label.
///
/// Return this from a helper such as `topic_picker()` and pass it to
/// [`Resource::nested`]. Clones share the target declaration. The enclosing
/// reference, organization and actor are resolved separately for each use.
pub struct RelationView<T, Site = ()> {
    resource: Arc<Resource<T, Site>>,
    label: Option<&'static Field>,
}

impl<T, Site> From<Resource<T, Site>> for RelationView<T, Site> {
    fn from(resource: Resource<T, Site>) -> Self {
        Self {
            resource: Arc::new(resource),
            label: None,
        }
    }
}

impl<T, Site> Clone for RelationView<T, Site> {
    fn clone(&self) -> Self {
        Self {
            resource: self.resource.clone(),
            label: self.label,
        }
    }
}

impl<T: Policy<Site>, Site: 'static> RelationView<T, Site> {
    pub(super) fn bind<M: Model>(
        self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        pickers: &mut Vec<Picker>,
    ) -> Arc<Resource<T, Site>> {
        if let Some(label) = self.label {
            let mut picker = Picker::new(via, self.resource.clone(), label, None);
            picker.nested = true;
            pickers.push(picker);
        }
        self.resource
    }
}

pub(super) struct Picker {
    field: &'static Field,
    valid: bool,
    nested: bool,
    from_staff_editor: bool,
    choices: Box<dyn target::Choices>,
}

impl Picker {
    // Only created from a checked LabelPath. The target's independent
    // editor must also be present with that exact readable label. Site
    // assembly checks it after every module has been registered.
    pub(super) fn staff<T: Policy>(field: &'static Field, label: &'static Field) -> Self {
        Self {
            field,
            valid: field.target == Some(T::TABLE)
                && T::field(label.name).is_ok_and(|f| f == label && f.readable),
            nested: false,
            from_staff_editor: true,
            choices: Box::new(target::Source {
                resource: Arc::new(Resource::<T>::new().read_only()),
                label,
                eligible: None,
            }),
        }
    }

    fn new<M: Model, T: Policy<Site>, Site: 'static>(
        via: Column<M, impl Relation<T> + Store + 'static>,
        choices: Arc<Resource<T, Site>>,
        label: &'static Field,
        eligible: Option<fn(&Actor) -> Filter<T>>,
    ) -> Self {
        Self {
            field: via.field(),
            valid: via.references::<T>(),
            nested: false,
            from_staff_editor: false,
            choices: Box::new(target::Source {
                resource: choices,
                label,
                eligible,
            }),
        }
    }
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
        self.pickers
            .push(Picker::new(via, Arc::new(choices), label.field(), None));
        self
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Require a visible target with a readable key and nonempty label.
    /// Works without an admin site or the HTML feature. Adding or replacing
    /// the admin presentation does not change this rule.
    pub fn relation<T: Policy<ChildSite>, ChildSite: 'static>(
        mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        choices: Resource<T, ChildSite>,
        label: Column<T, impl Ordered<Bound = String>>,
    ) -> Self {
        self.pickers
            .push(Picker::new(via, Arc::new(choices), label.field(), None));
        self
    }

    /// Pair this projection with a text label for [`Resource::nested`].
    /// The target must expose both its key and the label. Selection,
    /// assignment and nested reads share this same resource's policy.
    pub fn picker(self, label: Column<M, impl Ordered<Bound = String>>) -> RelationView<M, Site> {
        RelationView {
            resource: Arc::new(self),
            label: Some(label.field()),
        }
    }

    /// Return a nested object and offer searchable choices for its scalar
    /// input key. The same target instance owns read scope, field access,
    /// label visibility, search and locked assignment checks. Its read
    /// schema must include a public key and text label.
    ///
    /// The form uses the nested input name (for example `press_id`).
    /// A blank optional choice clears the link. Omitting it on PATCH or
    /// choosing "keep" in an edit form preserves the current relationship.
    pub fn nested_with_picker<T: Policy<ChildSite>, ChildSite: 'static>(
        self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        child: Resource<T, ChildSite>,
        label: Column<T, impl Ordered<Bound = String>>,
    ) -> Self {
        self.nested(via, child.picker(label))
    }

    /// Restrict new assignments further without hiding readable historical
    /// links. Candidates and submissions use the same predicate. On submit,
    /// the command rechecks membership, policy and the locked target row.
    /// Omit a key on PATCH to retain a link, even after enrollment closes.
    /// To hide the link on reads as well, narrow the target resource.
    pub fn relation_for<T: Policy<ChildSite>, ChildSite: 'static>(
        mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        choices: Resource<T, ChildSite>,
        label: Column<T, impl Ordered<Bound = String>>,
        eligible: fn(&Actor) -> Filter<T>,
    ) -> Self {
        self.pickers.push(Picker::new(
            via,
            Arc::new(choices),
            label.field(),
            Some(eligible),
        ));
        self
    }

    pub(super) fn pickers(&self) -> impl Iterator<Item = &Picker> {
        self.pickers
            .iter()
            .chain(self.admin.iter().flat_map(|a| &a.pickers))
    }

    pub(super) fn has_pickers(&self) -> bool {
        self.pickers().next().is_some()
    }

    pub(super) fn has_scalar_pickers(&self, columns: Option<&[&Field]>) -> bool {
        self.pickers()
            .any(|p| !p.nested && columns.is_none_or(|fields| fields.contains(&p.field)))
    }

    pub(super) fn has_picker(&self, field: &Field) -> bool {
        self.pickers().any(|picker| picker.field.name == field.name)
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
                || self.is_nested(field) != picker.nested
                || self.order.iter().any(|order| order.field() == field)
                || matches!(
                    self.rules.name(field),
                    "password" | "password_confirm" | "token"
                )
            {
                return Err(Error::Schema(format!(
                    "{}.{}: choose a distinct readable reference without separate nested projection or key ordering",
                    self.name, field.name
                )));
            }
            if picker.from_staff_editor {
                if self.standalone.is_none() || parent.is_some() {
                    return Err(Error::Forbidden);
                }
            } else {
                picker.choices.register(registry, parent, picker.nested)?;
            }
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
        let Some(picker) = self.pickers().find(|p| p.field == via) else {
            return self.nested_allowed(db, actor, via, parent, locked).await;
        };
        if locked {
            picker
                .choices
                .accepts(db, actor, parent, target::Check::Existing)
                .await
        } else {
            Ok(picker
                .choices
                .labels(db, Some(actor), BTreeSet::from([parent]))
                .await?
                .contains_key(&parent))
        }
    }

    /// In an existing parent editor, offer empty inline slots only when
    /// new assignments to this parent are still allowed. A permitted
    /// candidate also satisfies the regular visibility check.
    pub(super) async fn parent_candidate(
        &self,
        db: &mut Conn,
        actor: &Actor,
        via: &Field,
        parent: ObjectId,
    ) -> Result<Option<bool>> {
        let Some(picker) = self.pickers().find(|p| p.field == via) else {
            return Ok(None);
        };
        picker
            .choices
            .accepts(db, actor, parent, target::Check::Candidate)
            .await
            .map(Some)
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
        for (field, picker) in self.pickers().map(|p| (p.field, Some(p))).chain(
            self.nested
                .iter()
                .filter(|n| !self.has_picker(n.via))
                .map(|n| (n.via, None)),
        ) {
            let name = self.input_name(field);
            let Some(value) = bound.input.get(name) else {
                continue;
            };
            if value.is_null() {
                continue;
            }
            let id = value.as_str().ok_or(Error::Internal)?.parse()?;
            let allowed = if let Some(picker) = picker {
                picker
                    .choices
                    .accepts(conn, actor, id, target::Check::Assign)
                    .await?
            } else {
                self.nested_allowed(conn, actor, field, id, true).await?
            };
            if !allowed {
                return Err(Error::field(name, "invalid_value"));
            }
        }
        Ok(())
    }

    /// A named action can compute an assignment from the locked record or
    /// from a SQL expression. Check the resulting key before audit, events
    /// and commit. Do not expose the chosen column or target in the error.
    pub(super) async fn check_action_choices(
        &self,
        conn: &mut Conn,
        actor: &Actor,
        fields: &[&Field],
        updated: &M,
    ) -> Result<()> {
        for picker in self.pickers().filter(|p| fields.contains(&p.field)) {
            let value = updated.value(picker.field);
            if value.is_null() {
                continue;
            }
            let id = serde_json::from_value(value).map_err(|_| Error::Storage)?;
            if !picker
                .choices
                .accepts(conn, actor, id, target::Check::Assign)
                .await?
            {
                return Err(Error::Constraint);
            }
        }
        Ok(())
    }

    // Nested projections already read their permitted target objects in
    // batches. Only scalar relationships need a separate set of labels.
    pub(super) async fn expand_pickers(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        items: &mut [Visible<M>],
        needed: impl Fn(&Field) -> bool,
    ) -> Result<()> {
        // Standalone editors already fetch their page's related labels
        // in related_labels, which also serves non-editable references.
        for picker in self
            .pickers()
            .filter(|p| !p.nested && !p.from_staff_editor && needed(p.field))
        {
            let field = picker.field;
            let mut ids = BTreeSet::new();
            let mut owners = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if !item.access.permits(field) {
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
        columns: Option<&[&Field]>,
    ) -> Value
    where
        M: Policy<Site>,
    {
        let mut output = self.select(resource, columns);
        for picker in resource.pickers().filter(|p| !p.nested) {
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
