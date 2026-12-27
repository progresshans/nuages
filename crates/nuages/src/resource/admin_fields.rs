//! Layout is applied to already authorized parent controls. The schema,
//! input binder and row policies remain the only sources of editable fields.
use super::{Admin, Field, Model, Policy, Resource};
use crate::{Error, Result, data::Selection};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Section {
    legend: Option<&'static str>,
    fields: Vec<&'static Field>,
}

impl<M: Model> Admin<M> {
    /// Place these model inputs in the given order on add and change forms.
    /// Pass a single column or a tuple. Unlisted controls keep their relative
    /// order after all declared groups.
    pub fn field_order(self, columns: impl Selection<M>) -> Self {
        self.form_section(None, columns)
    }

    /// Group editable model inputs under a legend on add and change forms.
    /// Calls to this method and [Self::field_order] compose in display order.
    /// An empty section disappears when permissions or the operation hide
    /// every control in it.
    pub fn fieldset(self, legend: &'static str, columns: impl Selection<M>) -> Self {
        self.form_section(Some(legend), columns)
    }

    fn form_section(mut self, legend: Option<&'static str>, columns: impl Selection<M>) -> Self {
        let mut fields = Vec::new();
        columns.declared_fields(&mut fields);
        self.form_sections.push(Section { legend, fields });
        self
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn validate_form_sections(&self, admin: &Admin<M>) -> Result<()> {
        let fail = |reason: &str| Error::Schema(format!("{}: {reason}", self.name));
        if !admin.form_sections.is_empty() && !self.admin_writable() {
            return Err(fail(
                "read-only admin cannot configure add or change fields",
            ));
        }
        let mut seen = BTreeSet::new();
        for block in &admin.form_sections {
            if block.legend.is_some_and(|legend| legend.trim().is_empty()) {
                return Err(fail("admin fieldsets need a visible legend"));
            }
            for &field in &block.fields {
                let options = self.rules.options(field);
                if M::field(field.name)? != field
                    || !(options.writable(field, true) || options.writable(field, false))
                {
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

    pub(super) fn arrange_admin_fields(&self, fields: &mut [Value], layout: &mut Value) {
        let Some(admin) = self
            .admin
            .as_ref()
            .filter(|admin| !admin.form_sections.is_empty())
        else {
            return;
        };
        let mut positions = BTreeMap::new();
        for (group, section) in admin.form_sections.iter().enumerate() {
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
            let legend = admin
                .form_sections
                .get(order(&group[0]).0)
                .and_then(|s| s.legend);
            sections.push(json!({"legend": legend, "start": start, "end": end}));
            start = end;
        }
        layout["fieldsets"] = sections.into();
    }
}
