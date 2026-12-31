//! A resource may narrow an existing declaration. Storage identity and the
//! model's upper bounds stay on the original typed column.
use super::{Column, Field, Kind, Policy, Resource, computed::ComputedText};
use crate::{Error, Form, Result, forms::valid_name};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    marker::PhantomData,
};

/// Per-resource input and display options. They never modify stored metadata.
#[derive(Default, Clone)]
pub struct FieldOptions {
    pub(crate) control: crate::forms::Control,
    alias: Option<&'static str>,
    relation_key: Option<&'static str>,
    label: Option<&'static str>,
    max_len: Option<usize>,
    pub(super) trim: bool,
    multiline: bool,
    no_read: bool,
    // Only set for a checked, non-private standalone relation edge.
    editor_reference: bool,
    omit_response: bool,
    redisplay_input: bool,
    no_create: bool,
    no_update: bool,
    require_create: bool,
    require_update: bool,
}
impl FieldOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub(super) fn editor_reference() -> Self {
        Self {
            editor_reference: true,
            ..Self::default()
        }
    }

    pub fn alias(mut self, name: &'static str) -> Self {
        self.alias = Some(name);
        self
    }
    /// Set the scalar input name for an assignable nested reference.
    /// Defaults to `<field>_id`. The nested response uses the field alias.
    pub fn relation_key(mut self, name: &'static str) -> Self {
        self.relation_key = Some(name);
        self
    }
    /// Show plain text next to the control and in the request description.
    pub fn help(mut self, text: &'static str) -> Self {
        self.control.help = Some(text);
        self
    }
    /// Use an application template for the control inside its existing label
    /// and errors. It receives field, attrs and value with HTML autoescaping.
    pub fn widget(mut self, template: &'static str) -> Self {
        self.control.widget = Some(template);
        self
    }
    /// A select with (wire value, displayed label) pairs, checked on writes.
    pub fn choices(mut self, options: &'static [(&'static str, &'static str)]) -> Self {
        self.control.choices = Some(options);
        self
    }
    /// Get the choices for the current actor. Never included in public API
    /// schemas. Recheck business permissions when committing a change.
    pub fn choices_for(
        mut self,
        provider: fn(Option<&crate::auth::Actor>) -> Vec<(String, String)>,
    ) -> Self {
        self.control.provider = Some(provider);
        self
    }
    /// Limit a FilePath to a trusted set of existing relative names.
    pub fn file_choices(mut self, files: crate::FileChoices) -> Self {
        self.control.files = Some(files);
        self
    }
    pub fn label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }
    pub fn max_len(mut self, limit: usize) -> Self {
        self.max_len = Some(limit);
        self
    }
    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }
    pub fn trim(mut self) -> Self {
        self.trim = true;
        self
    }
    pub fn create_only(mut self) -> Self {
        self.no_update = true;
        self
    }
    pub fn update_only(mut self) -> Self {
        self.no_create = true;
        self
    }
    pub fn read_only(mut self) -> Self {
        self.no_create = true;
        self.no_update = true;
        self
    }
    /// Hide the value on reads and use a masked entry for text. For ordinary
    /// intake data on a closed response see [Self::omit_from_response].
    pub fn write_only(mut self) -> Self {
        self.no_read = true;
        self
    }
    /// Keep a non-secret input out of this response while showing the user
    /// what they type. Never prefill or echo it, even on validation failure.
    /// Model-level write-only fields, nested keys and [Self::write_only]
    /// retain their original masking irrespective of builder order.
    #[must_use]
    pub fn omit_from_response(mut self) -> Self {
        self.omit_response = true;
        self
    }

    /// Keep this non-secret intake value out of responses, but let the
    /// user correct their own submitted text on a failed HTML form. The
    /// stored value is never supplied, including on an edit form.
    /// Does not relax a write-only field, credential, reference or policy.
    #[must_use]
    pub fn redisplay_input(mut self) -> Self {
        self.omit_response = true;
        self.redisplay_input = true;
        self
    }

    pub(super) fn may_redisplay(&self, field: &Field, name: &str) -> bool {
        let reserved = |key: &str| {
            matches!(
                key,
                "password"
                    | "password_confirm"
                    | "token"
                    | "csrf"
                    | "factor"
                    | "current_password"
                    | "new_password"
                    | "recovery_code"
                    | "otp"
            )
        };
        self.redisplay_input
            && self.plain_entry(field)
            && !reserved(field.name)
            && !reserved(name)
            && !matches!(field.kind, Kind::Bool | Kind::Document)
    }

    pub(super) fn plain_entry(&self, field: &Field) -> bool {
        self.omit_response
            && !self.no_read
            && field.readable
            && !field.kind.is_ref()
            && !matches!(field.name, "password" | "password_confirm" | "token")
    }

    pub fn required_on_create(mut self) -> Self {
        self.require_create = true;
        self
    }
    pub fn required_on_update(mut self) -> Self {
        self.require_update = true;
        self
    }

    pub(crate) fn trims(&self) -> bool {
        self.trim
    }
    pub(crate) fn readable(&self, f: &Field) -> bool {
        (f.readable || self.editor_reference) && !self.no_read && !self.omit_response
    }
    pub(crate) fn writable(&self, f: &Field, create: bool) -> bool {
        if create {
            (f.create || self.editor_reference) && !self.no_create
        } else {
            (f.update || self.editor_reference) && !self.no_update
        }
    }
    pub(crate) fn required(&self, create: bool) -> bool {
        if create {
            self.require_create
        } else {
            self.require_update
        }
    }
    // This copy is only used to validate/display external data. Keep the
    // logical model name for value access and the original Field for SQL.
    pub(crate) fn descriptor(&self, f: &Field, read: bool, nested: bool) -> Field {
        let mut field = f.clone();
        // The scalar key is input only. Never prefill an edit form from
        // the stored FK when a nested read might hide the target or its id.
        field.readable = self.readable(f) && (read || !nested);
        field.create = self.writable(f, true);
        field.update = self.writable(f, false);
        if !read {
            field.max_len = self.max_len.or(f.max_len);
        }
        field.multiline |= self.multiline;
        field.label = self.label.unwrap_or(f.label);
        field
    }
}

/// Optional refinements for a registered resource. A field that is not
/// mentioned keeps the policy and directions declared by the model.
pub struct Schema<M> {
    pub(crate) rules: Rules,
    marker: PhantomData<fn() -> M>,
}
impl<M> Default for Schema<M> {
    fn default() -> Self {
        Self {
            rules: Rules::default(),
            marker: PhantomData,
        }
    }
}

impl<M> Schema<M> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn field<T>(self, column: Column<M, T>, options: FieldOptions) -> Self {
        self.refine(column.field(), options)
    }
    pub(super) fn refine(mut self, field: &'static Field, options: FieldOptions) -> Self {
        if self
            .rules
            .columns
            .insert(field.name, (field, options))
            .is_some()
        {
            self.rules.duplicate = Some(field.name);
        }
        self
    }

    /// Add optional read-only text to this resource. Inputs are the selected
    /// response names after aliases. The function receives just those values,
    /// after row, field and nested policies. A missing or null input skips the
    /// function. Return None to omit the result. Use a pure function of the
    /// provided values, without I/O or side effects.
    pub fn computed_text(
        mut self,
        name: &'static str,
        label: &'static str,
        inputs: &'static [&'static str],
        compute: fn(&Value) -> Option<String>,
    ) -> Self {
        self.rules
            .computed
            .push(ComputedText::wire(name, label, inputs, compute));
        self
    }
    pub fn create_inputs(mut self, form: Form) -> Self {
        if self.rules.create.replace(form).is_some() {
            self.rules.duplicate = Some("create inputs")
        }
        self
    }
    pub fn update_inputs(mut self, form: Form) -> Self {
        if self.rules.update.replace(form).is_some() {
            self.rules.duplicate = Some("update inputs")
        }
        self
    }
}

#[derive(Default)]
pub(crate) struct Rules {
    declared: bool,
    columns: BTreeMap<&'static str, (&'static Field, FieldOptions)>,
    create: Option<Form>,
    update: Option<Form>,
    computed: Vec<ComputedText>,
    pub(super) duplicate: Option<&'static str>,
}
impl Rules {
    pub(super) fn widget_templates(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.columns
            .values()
            .filter_map(|(_, o)| o.control.widget)
            .chain(
                self.create
                    .iter()
                    .chain(&self.update)
                    .flat_map(Form::templates),
            )
    }

    pub(crate) fn computed_texts(&self) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
        self.computed.iter().map(|c| (c.name, c.label))
    }

    pub(super) fn compute(&self, projected: &mut Value) {
        for text in &self.computed {
            if let Some(value) = text.evaluate(self, projected, &()) {
                projected[text.name] = Value::String(value);
            }
        }
    }

    pub(crate) fn options(&self, f: &Field) -> FieldOptions {
        let mut options = self
            .columns
            .get(f.name)
            .map(|(_, r)| r.clone())
            .unwrap_or_default();
        if options.writable(f, true) || options.writable(f, false) {
            options.control.help = options.control.help.or(f.help);
            if options.readable(f) || options.plain_entry(f) {
                options.control.inherit_choices(f);
            }
        }
        options
    }
    pub(crate) fn name(&self, f: &Field) -> &'static str {
        self.options(f).alias.unwrap_or(f.name)
    }
    pub(crate) fn input_name(&self, f: &Field, nested: bool) -> &'static str {
        if nested {
            self.options(f).relation_key.unwrap_or(f.column)
        } else {
            self.name(f)
        }
    }
    pub(crate) fn label(&self, f: &Field) -> &'static str {
        self.options(f).label.unwrap_or(f.label)
    }
    pub(crate) fn inputs(&self, create: bool) -> Option<&Form> {
        if create {
            self.create.as_ref()
        } else {
            self.update.as_ref()
        }
    }
}

// Wire names belong to the record. HTML navigation, media and actions
// have separate namespaces and do not constrain a resource's public aliases.
fn output_name(name: &str) -> bool {
    valid_name(name) && name != "id"
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn input_name(&self, f: &Field) -> &'static str {
        self.rules.input_name(f, self.is_nested(f))
    }

    /// Apply a model-bound schema to generated pages, the admin and JSON.
    pub fn with_schema(mut self, schema: Schema<M>) -> Self {
        let mut rules = schema.rules;
        if self.rules.declared {
            rules.duplicate = Some("schema");
        }
        rules.declared = true;
        self.rules = std::sync::Arc::new(rules);
        self
    }
    pub(super) fn validate_schema(&self) -> Result<()> {
        let rules = &self.rules;
        let invalid =
            |name: &str, reason: &str| Error::Schema(format!("{}.{} {reason}", self.name, name));
        if let Some(name) = rules.duplicate {
            return Err(invalid(name, "has duplicate schema declarations"));
        }
        let mut names: BTreeSet<_> = M::FIELDS.iter().flat_map(|f| [f.name, f.column]).collect();
        for (field, options) in rules.columns.values() {
            let field = *field;
            let f = M::field(field.name)?;
            let bad = |why: &str| invalid(f.name, why);
            if options.editor_reference
                && (self.standalone.is_none()
                    || !f.kind.is_ref()
                    || f.from_actor
                    || !f.related.is_empty()
                    || !M::COLUMNS.contains(&f.column)
                    || f.readable
                    || f.create
                    || f.update)
            {
                return Err(bad("needs an inferred staff reference"));
            }
            if field != f
                || (!options.editor_reference && !f.readable && !f.create && !f.update)
                || !self.includes(f)
            {
                return Err(bad("must be selected on this model"));
            }
            let readable = options.readable(f);
            let create = options.writable(f, true);
            let update = options.writable(f, false);
            if !readable && (self.read_only || !create && !update)
                || options.require_create && !create
                || options.require_update && !update
            {
                return Err(bad("has incompatible read and write directions"));
            }
            if !self.read_only && f.create && !create && f.required_on_create() {
                return Err(bad("cannot omit a required insert value"));
            }
            if self.read_only && (options.require_create || options.require_update) {
                return Err(bad("cannot require input on a read-only resource"));
            }
            if (f.kind.is_key() || f.kind == Kind::Revision) && !readable {
                return Err(bad("cannot hide a key or version"));
            }
            if let Some(alias) = options.alias {
                if f.kind.is_key()
                    || f.kind == Kind::Revision
                    || !output_name(alias)
                    || alias != f.name && !names.insert(alias)
                {
                    return Err(bad("has an invalid or colliding external name"));
                }
            }
            if let Some(key) = options.relation_key {
                if self.read_only
                    || !self.is_nested(f)
                    || !(create || update)
                    || !output_name(key)
                    || (key != f.column && !names.insert(key))
                {
                    return Err(bad(
                        "needs a distinct input key on a writable nested reference",
                    ));
                }
            }
            let control = rules.options(f).control;
            let mut input = options.descriptor(f, false, self.is_nested(f));
            if options.plain_entry(f)
                && control.select()
                && !options.control.select()
                && control.widget.is_none()
            {
                // An inferred enum select is a normal intake control. Only
                // validate its choices as visible; response projection and
                // prefill/redisplay still use the unmodified descriptor.
                input.readable = true;
            }
            control.validate(&input, options.trim, M::text_rule(f.name))?;
            if options.control.select() && (self.read_only || !(create || update)) {
                return Err(bad("requires a writable field for choices"));
            }
            if options.label.is_some_and(|s| s.trim().is_empty())
                || (options.multiline || options.trim || options.max_len.is_some())
                    && f.kind != Kind::Text
                || (!readable && (options.trim || options.multiline))
                || options
                    .max_len
                    .is_some_and(|n| n == 0 || f.max_len.is_some_and(|max| n > max))
            {
                return Err(bad(
                    "has incompatible text options or would widen its storage bound",
                ));
            }
        }
        let mut validate_text =
            |name: &'static str, label: &str, inputs: Vec<&str>, columns: &[&Field]| {
                if !output_name(name) || !names.insert(name) || label.trim().is_empty() {
                    return Err(invalid(
                        name,
                        "needs a distinct output name and nonempty label",
                    ));
                }
                // Only actual projected columns can be inputs. This excludes
                // computed siblings, write-only extras and unselected columns.
                let mut seen = BTreeSet::new();
                if inputs.is_empty()
                    || inputs.iter().any(|&source| {
                        !seen.insert(source)
                            || !M::FIELDS.iter().any(|f| {
                                self.readable(f)
                                    && rules.name(f) == source
                                    && (columns.is_empty() || columns.contains(&f))
                            })
                    })
                {
                    return Err(invalid(
                        name,
                        "needs distinct selected, readable fields by their response names",
                    ));
                }
                Ok(())
            };
        for text in &rules.computed {
            validate_text(text.name, text.label, text.inputs(rules).collect(), &[])?;
        }
        if let Some(admin) = &self.admin {
            for text in &admin.computed {
                validate_text(
                    text.name,
                    text.label,
                    text.inputs(rules).collect(),
                    &admin.columns,
                )?;
            }
        }
        for create in [true, false] {
            let form = rules.inputs(create);
            if self.read_only && form.is_some() {
                return Err(invalid(
                    "inputs",
                    "cannot add inputs to a read-only resource",
                ));
            }
            if self.read_only || (form.is_none() && self.nested.is_empty()) {
                continue;
            }
            let sources = M::FIELDS
                .iter()
                .filter(|f| rules.options(f).writable(f, create))
                .map(|f| (self.input_name(f), f.kind))
                .collect::<Vec<_>>();
            // A generated relation key can be a different column's logical
            // name, even when their physical DB column names are distinct.
            let mut seen = BTreeSet::new();
            for &(name, _) in &sources {
                if !seen.insert(name) {
                    return Err(invalid(
                        name,
                        "is an ambiguous input. Choose a distinct relation_key or alias",
                    ));
                }
            }
            let Some(form) = form else { continue };
            for extra in &form.fields {
                if names.contains(extra.field.name) {
                    return Err(invalid(extra.field.name, "would shadow a resource field"));
                }
            }
            form.validate(&sources)?;
        }
        Ok(())
    }
}
