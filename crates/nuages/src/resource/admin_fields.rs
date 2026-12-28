//! Layout is applied to already authorized parent controls. The schema,
//! input binder and row policies remain the only sources of editable fields.
use super::{Actor, Admin, Field, Model, Policy, Resource};
use crate::{
    Error, Result,
    data::{FlatProjection, ReadSchema, Selection},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

struct Section {
    legend: Option<&'static str>,
    fields: Vec<&'static Field>,
}

/// Display order and groups for a set of already authorized admin controls.
/// Build a layout once in [Admin::add_fields], [Admin::change_fields] or
/// [Admin::fields_when]. Leaving a field unlisted does not hide it.
pub struct AdminFields<M> {
    sections: Vec<Section>,
    model: std::marker::PhantomData<fn() -> M>,
}

impl<M> Default for AdminFields<M> {
    fn default() -> Self {
        Self {
            sections: Vec::new(),
            model: std::marker::PhantomData,
        }
    }
}

impl<M: Model> AdminFields<M> {
    /// Place these inputs together in display order without a legend.
    pub fn field_order(self, columns: impl Selection<M>) -> Self {
        self.section(None, columns)
    }

    /// Group these inputs under a legend. Empty groups disappear.
    pub fn fieldset(self, legend: &'static str, columns: impl Selection<M>) -> Self {
        self.section(Some(legend), columns)
    }

    fn section(mut self, legend: Option<&'static str>, columns: impl Selection<M>) -> Self {
        let mut fields = Vec::new();
        columns.declared_fields(&mut fields);
        self.sections.push(Section { legend, fields });
        self
    }
}

type Condition<M> = fn(&Actor, Option<&M>) -> bool;

pub(super) struct Layouts<M> {
    shared: AdminFields<M>,
    add: AdminFields<M>,
    change: AdminFields<M>,
    rules: Vec<(Condition<M>, AdminFields<M>)>,
}

impl<M> Default for Layouts<M> {
    fn default() -> Self {
        Self {
            shared: AdminFields::default(),
            add: AdminFields::default(),
            change: AdminFields::default(),
            rules: Vec::new(),
        }
    }
}

impl<M> Layouts<M> {
    fn select(&self, actor: &Actor, row: Option<&M>) -> &[Section] {
        for (applies, layout) in &self.rules {
            if applies(actor, row) {
                return &layout.sections;
            }
        }
        let selected = if row.is_none() {
            &self.add
        } else {
            &self.change
        };
        if selected.sections.is_empty() {
            &self.shared.sections
        } else {
            &selected.sections
        }
    }
}

impl<M: Model> Admin<M> {
    /// Append the display columns of a flat read projection, in declaration
    /// order. Existing visibility checks still apply to every field. This
    /// does not change add/change controls or grant write access.
    pub fn columns<P: ReadSchema<M> + FlatProjection<M>>(mut self) -> Self {
        P::columns().declared_fields(&mut self.columns);
        self
    }

    /// Set the default order when no conditional or operation layout applies.
    pub fn field_order(mut self, columns: impl Selection<M>) -> Self {
        self.form_layouts.shared = self.form_layouts.shared.field_order(columns);
        self
    }

    /// Group a default set of inputs under a legend on add and change forms.
    /// Unlisted controls follow in their original order. Both ordering methods
    /// compose in declaration order within each layout.
    pub fn fieldset(mut self, legend: &'static str, columns: impl Selection<M>) -> Self {
        self.form_layouts.shared = self.form_layouts.shared.fieldset(legend, columns);
        self
    }

    /// Configure a separate add layout in place of the default grouping.
    pub fn add_fields(mut self, configure: impl FnOnce(AdminFields<M>) -> AdminFields<M>) -> Self {
        self.form_layouts.add = configure(self.form_layouts.add);
        self
    }

    /// Configure a separate change layout in place of the default grouping.
    pub fn change_fields(
        mut self,
        configure: impl FnOnce(AdminFields<M>) -> AdminFields<M>,
    ) -> Self {
        self.form_layouts.change = configure(self.form_layouts.change);
        self
    }

    /// Select the first matching layout before considering add/change defaults.
    /// The predicate sees the authorized actor and stored row (None for add),
    /// never posted values. Use only distinctions safe to reveal in the UI.
    /// Layouts do not grant access or alter the input binder.
    pub fn fields_when(
        mut self,
        applies: fn(&Actor, Option<&M>) -> bool,
        configure: impl FnOnce(AdminFields<M>) -> AdminFields<M>,
    ) -> Self {
        self.form_layouts
            .rules
            .push((applies, configure(AdminFields::default())));
        self
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn validate_form_sections(&self, admin: &Admin<M>) -> Result<()> {
        let layouts = &admin.form_layouts;
        let variants = [
            (&layouts.shared, None),
            (&layouts.add, Some(true)),
            (&layouts.change, Some(false)),
        ];
        for (layout, create) in variants
            .into_iter()
            .chain(layouts.rules.iter().map(|(_, layout)| (layout, None)))
        {
            self.validate_layout(&layout.sections, create)?;
        }
        Ok(())
    }

    fn validate_layout(&self, sections: &[Section], create: Option<bool>) -> Result<()> {
        let fail = |reason: &str| Error::Schema(format!("{}: {reason}", self.name));
        if !sections.is_empty() && !self.admin_writable() {
            return Err(fail(
                "read-only admin cannot configure add or change fields",
            ));
        }
        let mut seen = BTreeSet::new();
        for block in sections {
            if block.legend.is_some_and(|legend| legend.trim().is_empty()) {
                return Err(fail("admin fieldsets need a visible legend"));
            }
            for &field in &block.fields {
                let options = self.rules.options(field);
                let writable = match create {
                    Some(create) => options.writable(field, create),
                    None => options.writable(field, true) || options.writable(field, false),
                };
                if M::field(field.name)? != field || !writable {
                    return Err(fail(&format!(
                        "{} is not an editable admin field",
                        field.name
                    )));
                }
                if !seen.insert(field.name) {
                    return Err(fail(&format!("duplicate admin form field {}", field.name)));
                }
            }
        }
        Ok(())
    }

    pub(super) fn arrange_admin_fields(
        &self,
        actor: &Actor,
        row: Option<&M>,
        fields: &mut [Value],
        layout: &mut Value,
    ) {
        let Some(admin) = &self.admin else { return };
        let groups = admin.form_layouts.select(actor, row);
        if groups.is_empty() {
            return;
        }
        let mut positions = BTreeMap::new();
        for (group, section) in groups.iter().enumerate() {
            for (index, field) in section.fields.iter().enumerate() {
                // Resolve aliases and nested relation input names (e.g. product_id).
                positions.insert(self.input_name(field), (group, index));
            }
        }
        let order = |control: &Value| {
            positions
                .get(control["name"].as_str().unwrap_or_default())
                .copied()
                .unwrap_or((usize::MAX, 0))
        };
        fields.sort_by_key(order);
        // Keep one flat collection for the error summary, ordinary widgets,
        // and redisplay sanitization. Sections carry only visible ranges.
        let mut sections = Vec::new();
        let mut start = 0;
        for group in fields.chunk_by(|a, b| order(a).0 == order(b).0) {
            let end = start + group.len();
            let legend = groups.get(order(&group[0]).0).and_then(|s| s.legend);
            sections.push(json!({"legend": legend, "start": start, "end": end}));
            start = end;
        }
        layout["fieldsets"] = sections.into();
    }
}
