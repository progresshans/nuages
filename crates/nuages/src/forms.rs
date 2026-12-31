//! Standalone inputs and fields selected from a model share scalar
//! conversion and field errors. Selecting a field grants no storage access.
mod control;
mod fields;
mod formset;
mod model;
pub(crate) use control::Control;
pub use fields::{ModelForm, ModelInputs};
pub(crate) use formset::row_index;
pub use formset::{FormRow, FormSet};
use std::{collections::BTreeSet, sync::Arc};

use crate::{
    Error, FieldError, Result,
    auth::Actor,
    data::{Column, Field, Kind, Model, TextRule},
    input::{self, Fields},
    resource::bind,
    spec,
};
use serde_json::{Value, json};

pub(crate) fn text_widget(field: &Field) -> &'static str {
    match field.text_format {
        Some(crate::data::TextFormat::Url) => "url",
        _ => "text",
    }
}

/// Decode arrays only for explicitly declared fields. Keep standalone row
/// names distinct from model-backed inline controls.
#[derive(Clone, Default)]
pub(crate) struct Repeated {
    plain: Vec<&'static str>,
    inlines: Vec<(&'static str, &'static str)>,
    formsets: Vec<(&'static str, &'static str)>,
}
impl Repeated {
    pub fn include(&mut self, group: &'static str, form: &Form) {
        if group.is_empty() {
            self.plain.extend(form.repeated_names());
            for set in &form.formsets {
                self.formsets
                    .extend(set.row.repeated_names().map(|field| (set.name, field)));
            }
        } else {
            self.inlines
                .extend(form.repeated_names().map(|field| (group, field)));
        }
    }
    pub fn contains(&self, key: &str) -> bool {
        self.plain.contains(&key)
            || formset::parts(key)
                .is_some_and(|(group, _, name)| self.formsets.contains(&(group, name)))
            || key
                .strip_prefix("inline.")
                .and_then(formset::parts)
                .is_some_and(|(group, _, name)| self.inlines.contains(&(group, name)))
    }
}

/// Validated external input names. Kept out of Debug and Serialize so a
/// password or invitation cannot be accidentally echoed as an entire record.
#[derive(Default)]
pub struct Values(pub(crate) Fields, model::Bindings);

impl Values {
    /// Consume the cleaned inputs, including arrays of form rows. JSON
    /// field names and scalar representations apply to both transports.
    pub fn into_typed<T: serde::de::DeserializeOwned>(self) -> Result<T> {
        input::typed(self.0, None)
    }
    /// Distinguish omission (None) from an explicit null (Some(Value::Null)).
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }
    pub fn text(&self, name: &str) -> Result<&str> {
        self.get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| Error::field(name, "required"))
    }
    /// Read a validated repeated input. Use get to check whether it was sent.
    pub fn list(&self, name: &str) -> Result<&[Value]> {
        self.get(name)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .ok_or_else(|| Error::field(name, "required"))
    }
    pub fn integer(&self, name: &str) -> Result<i64> {
        if let Some(value) = self.get(name).and_then(Value::as_i64) {
            return Ok(value);
        }
        self.text(name)?
            .parse()
            .map_err(|_| Error::field(name, "invalid_value"))
    }
    pub fn boolean(&self, name: &str) -> Result<bool> {
        self.get(name)
            .and_then(Value::as_bool)
            .ok_or_else(|| Error::field(name, "required"))
    }
}

// Keep the application-provided pattern and the validator together when a
// Form is shared by JSON and HTML routes. Invalid declarations surface when
// validating the form, before the first request.
struct Pattern {
    source: &'static str,
    validator: Option<jsonschema::Validator>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputUse {
    Create(std::any::TypeId),
    Update(std::any::TypeId),
    // A standalone argument borrows constraints, never a write grant.
    Argument { selectable: bool },
    // A customization replaced the chosen column or its write direction.
    Invalid,
}

/// One input to a form or a resource operation. An optional input may be
/// omitted. Use `nullable` to also allow an explicit null.
#[derive(Clone)]
pub struct Input {
    control: Control,
    repeated: bool,
    source: Option<(&'static Field, InputUse)>,
    text_rule: Option<TextRule>,
    validator: Option<crate::data::FieldValidator>,
    pub(crate) field: Field,
    required: bool,
    trim: bool,
    empty_as_null: bool,
    non_blank: bool,
    pattern: Option<Arc<Pattern>>,
    json_u32: bool,
    positive_i64: bool,
    non_negative: bool,
    confirm: Option<&'static str>,
}
pub(crate) fn float_input(field: &Field, text: &str) -> std::result::Result<Value, FieldError> {
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(Value::from)
        .ok_or_else(|| FieldError::new(field.name, "invalid_value"))
}

impl Input {
    fn new(name: &'static str, kind: Kind) -> Self {
        Self {
            control: Control::default(),
            repeated: false,
            source: None,
            text_rule: None,
            validator: None,
            field: Field {
                readable: true,
                create: true,
                update: true,
                ..Field::new(name, name, kind)
            },
            required: false,
            trim: false,
            empty_as_null: false,
            non_blank: false,
            pattern: None,
            json_u32: false,
            positive_i64: false,
            non_negative: false,
            confirm: None,
        }
    }
    /// Copy one declared scalar create input, including its label, limits,
    /// nullability and whether omission is allowed. No default is disclosed.
    pub fn for_create<M: Model, T>(column: Column<M, T>) -> Self {
        Self::from_column::<M>(
            column.field(),
            InputUse::Create(std::any::TypeId::of::<M>()),
        )
    }

    /// Copy a scalar update input. Omission is allowed unless required() is
    /// added. A missing value remains distinct from an explicit null.
    pub fn for_update<M: Model, T>(column: Column<M, T>) -> Self {
        Self::from_column::<M>(
            column.field(),
            InputUse::Update(std::any::TypeId::of::<M>()),
        )
    }

    /// Borrow a selectable scalar's label, conversion and limits for an
    /// independent command argument, including on storage-only models.
    /// No field becomes writable. Opt into presence with [Self::required].
    pub fn for_value<M: Model, T>(column: Column<M, T>) -> Self {
        let source = column.field();
        let selectable = M::COLUMNS.contains(&source.column)
            && M::field(source.name).is_ok_and(|actual| actual == source);
        Self::from_column::<M>(source, InputUse::Argument { selectable })
    }

    fn from_column<M: Model>(source: &'static Field, usage: InputUse) -> Self {
        let mut input = Self::new(source.name, source.kind);
        input.source = Some((source, usage));
        input.text_rule = M::text_rule(source.name);
        input.validator = M::validator(source.name);
        input.field.blank = source.blank;
        input.field.error_messages = source.error_messages;
        input.control.help = source.help;
        input.field.text_format = source.text_format;
        input.required = matches!(usage, InputUse::Create(_)) && source.required_on_create();
        input.field.label = source.label;
        input.field.multiline = source.multiline;
        input.field.max_len = source.max_len;
        input.field.min = source.min;
        input.field.max = source.max;
        input.field.numeric_integer = source.numeric_integer;
        input.field.nullable = source.nullable;
        input.field.readable = source.readable || matches!(usage, InputUse::Argument { .. });
        input
    }

    pub fn text(name: &'static str) -> Self {
        Self::new(name, Kind::Text)
    }
    /// A bare ASCII mailbox, preserving the case given by the caller.
    pub fn email(name: &'static str) -> Self {
        Self::formatted_text(name, crate::data::TextFormat::Email)
    }
    /// One ASCII route slug with letters, digits, hyphens or underscores.
    pub fn slug(name: &'static str) -> Self {
        Self::formatted_text(name, crate::data::TextFormat::Slug)
    }
    /// An absolute HTTP(S) link with a host and no user information.
    /// Checks syntax only. Applications decide whether to fetch a target.
    pub fn url(name: &'static str) -> Self {
        Self::formatted_text(name, crate::data::TextFormat::Url)
    }
    fn formatted_text(name: &'static str, format: crate::data::TextFormat) -> Self {
        let mut value = Self::text(name);
        value.field.text_format = Some(format);
        value.text_rule = Some(TextRule::new(None, false, None, None).with_format(format));
        value
    }
    pub fn integer(name: &'static str) -> Self {
        Self::new(name, Kind::Integer)
    }
    /// Canonical positive decimal string up to i64::MAX, including the
    /// same JSON Schema bounds as a model key. Does not resolve a record.
    pub fn positive_i64(name: &'static str) -> Self {
        let mut input = Self::integer(name).min(1);
        input.positive_i64 = true;
        input
    }
    pub fn boolean(name: &'static str) -> Self {
        Self::new(name, Kind::Bool)
    }
    pub fn date(name: &'static str) -> Self {
        Self::new(name, Kind::Date)
    }
    pub fn local_time(name: &'static str) -> Self {
        Self::new(name, Kind::LocalTime)
    }
    pub fn utc_datetime(name: &'static str) -> Self {
        Self::new(name, Kind::UtcDateTime)
    }
    pub fn decimal<const P: u8, const S: u8>(name: &'static str) -> Self {
        Self::new(
            name,
            Kind::Decimal {
                precision: P,
                scale: S,
            },
        )
    }
    /// A decimal string with up to 38 digits including the fraction.
    pub fn wide_decimal<const P: u8, const S: u8>(name: &'static str) -> Self {
        Self::new(
            name,
            Kind::WideDecimal {
                precision: P,
                scale: S,
            },
        )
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
    /// Rename the HTML/JSON input, its error path and the key in [Values].
    /// A field copied from a model keeps its label, limits, write direction
    /// and visibility. A resource's alias must be chosen explicitly here too.
    pub fn alias(mut self, name: &'static str) -> Self {
        self.field.name = name;
        self
    }
    /// Limit a FilePath to a trusted set of existing relative names.
    pub fn file_choices(mut self, files: crate::FileChoices) -> Self {
        self.control.files = Some(files);
        self
    }
    pub fn label(mut self, label: &'static str) -> Self {
        self.field.label = label;
        self
    }
    /// Accept a JSON array or repeated HTML controls with the same name.
    /// The standard widget is a multi-select for a choice list.
    pub fn repeated(mut self) -> Self {
        self.repeated = true;
        self
    }
    fn textarea_items(&self) -> bool {
        self.repeated && !self.control.select() && self.control.widget.is_none()
    }

    fn lines(parts: &[Value]) -> impl Iterator<Item = &str> {
        parts
            .iter()
            .filter_map(Value::as_str)
            .flat_map(str::lines)
            .filter(|s| !s.is_empty())
    }

    // Empty extra rows and actual binding must agree on the browser's
    // line endings. A select or custom widget sends discrete values instead.
    fn blank_control(&self, value: &Value) -> bool {
        let blank = |s: &str| {
            s.is_empty()
                || ((self.trim || self.text_rule.is_some_and(|r| r.trim))
                    && s.trim().is_empty()
                    && self
                        .text_rule
                        .is_none_or(|rule| rule.check_raw(self.field.name, s).is_ok()))
        };
        match value {
            Value::Array(parts) if self.textarea_items() => {
                parts.iter().all(Value::is_string) && Self::lines(parts).all(blank)
            }
            Value::Array(parts) if self.repeated => {
                parts.iter().all(|part| part.as_str().is_some_and(blank))
            }
            _ => value.as_str().is_some_and(blank),
        }
    }
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
    pub fn nullable(mut self) -> Self {
        self.field.nullable = true;
        self
    }
    pub fn secret(mut self) -> Self {
        self.field.readable = false;
        self
    }
    pub fn multiline(mut self) -> Self {
        self.field.multiline = true;
        self
    }
    pub fn trim(mut self) -> Self {
        self.trim = true;
        self
    }
    /// For nullable text, treat an empty JSON string like a blank HTML
    /// control. Applied after trimming. Omission still means no assignment.
    pub fn empty_as_null(mut self) -> Self {
        self.empty_as_null = true;
        self
    }
    /// Require a supplied string to contain a non-whitespace character.
    /// Preserve the original value unless [Self::trim] is also selected.
    pub fn non_blank(mut self) -> Self {
        self.non_blank = true;
        self
    }
    /// Set a JSON Schema pattern for text. Matching occurs after trimming
    /// when requested. Use ^ and $ to match the whole value.
    pub fn pattern(mut self, source: &'static str) -> Self {
        let validator = jsonschema::draft202012::new(&json!({"pattern":source})).ok();
        self.pattern = Some(Arc::new(Pattern { source, validator }));
        self
    }
    /// Accept a JSON integer in the u32 range, retaining any stricter model
    /// minimum. HTML uses canonical decimal digits. Both paths produce a
    /// number for typed deserialization and [Values::integer]. As with
    /// Serde u32, JSON must use integer notation, not 1.0 or 1e0.
    pub fn json_u32(mut self) -> Self {
        self.json_u32 = true;
        self
    }
    /// Restrict an exact decimal input to zero or greater. Precision and
    /// scale still come from its declaration and the value stays a string.
    pub fn non_negative(mut self) -> Self {
        self.non_negative = true;
        self
    }
    pub fn max_len(mut self, max: usize) -> Self {
        self.field.max_len = Some(max);
        self
    }
    pub fn min(mut self, min: i64) -> Self {
        self.field.min = Some(min);
        self
    }
    /// Require both inputs to contain matching nonempty text. Never
    /// redisplay or retain the confirmation.
    pub fn confirms(mut self, other: &'static str) -> Self {
        self.confirm = Some(other);
        self.secret().required()
    }
    /// A confirmation is consumed by the form. A repeated value needs
    /// collection storage. Neither supplies a single model assignment.
    pub(crate) fn stores_scalar(&self) -> bool {
        !self.repeated && self.confirm.is_none()
    }
    // An unselected checkbox sends no value. For optional model writes,
    // omission must remain distinct from choosing false.
    fn model_boolean(&self) -> bool {
        self.field.kind == Kind::Bool
            && matches!(
                self.source,
                Some((_, InputUse::Create(_) | InputUse::Update(_)))
            )
    }
    fn validate(&self) -> Result<()> {
        let f = &self.field;
        if let Some((source, InputUse::Invalid)) = self.source {
            return Err(Error::Schema(format!(
                "select model input {} once and preserve its source and operation",
                source.name
            )));
        }
        self.control.validate(f, self.trim, self.text_rule)?;
        if self.pattern.as_ref().is_some_and(|p| p.validator.is_none()) {
            return Err(Error::Schema(format!(
                "{}: invalid JSON Schema pattern",
                f.name
            )));
        }
        if self.repeated
            && (!f.readable
                || f.nullable
                || self.confirm.is_some()
                || (f.multiline && self.control.widget.is_none()))
        {
            return Err(Error::Schema(format!(
                "{}: repeated items must be non-null, public scalar inputs",
                f.name
            )));
        }
        if let Some((source, usage)) = self.source {
            let allowed = match usage {
                InputUse::Create(_) => source.create,
                InputUse::Update(_) => source.update,
                InputUse::Argument { selectable } => selectable,
                InputUse::Invalid => false,
            };
            if !allowed
                || source.from_actor
                || source.kind.is_ref()
                || source.kind.is_key()
                || matches!(source.kind, Kind::Revision | Kind::Document)
                || (f.nullable && !source.nullable)
                || source
                    .max_len
                    .is_some_and(|n| f.max_len.is_none_or(|max| max > n))
                || source.min.is_some_and(|n| f.min.is_none_or(|min| min < n))
            {
                return Err(Error::Schema(format!(
                    "{} must select a writable scalar and preserve the column limits",
                    f.name
                )));
            }
        }
        if !valid_name(f.name)
            || (self.empty_as_null
                && (!f.nullable
                    || f.kind != Kind::Text
                    || self.non_blank
                    || self.pattern.is_some()))
            || f.label.trim().is_empty()
            || f.max_len == Some(0)
            || (f.min.is_some() && f.kind != Kind::Integer)
            || f.min.zip(f.max).is_some_and(|(min, max)| min > max)
            || (self.json_u32
                && f.numeric_integer
                && (f.min.is_none_or(|n| n < 0) || f.max.is_none_or(|n| n > i64::from(u32::MAX))))
            || (self.json_u32
                && (f.kind != Kind::Integer || f.min.is_some_and(|n| n > i64::from(u32::MAX))))
            || (self.positive_i64 && (self.json_u32 || f.min != Some(1)))
            || (self.non_negative
                && !matches!(f.kind, Kind::Decimal { .. } | Kind::WideDecimal { .. }))
            || ((self.trim
                || self.non_blank
                || self.pattern.is_some()
                || f.multiline
                || f.max_len.is_some()
                || !f.readable)
                && f.kind != Kind::Text)
            || (!f.readable && (self.trim || f.multiline || f.nullable))
            || (matches!(f.kind, Kind::Decimal { .. } | Kind::WideDecimal { .. })
                && !f.kind.valid_decimal())
        {
            return Err(Error::Schema(format!(
                "invalid form options for {}",
                f.name
            )));
        }
        if (self.json_u32 || self.non_blank || self.pattern.is_some())
            && self.control.choices.is_some_and(|choices| {
                choices
                    .iter()
                    .any(|(value, _)| self.clean(&json!(value), true).is_err())
            })
        {
            return Err(Error::Schema(format!(
                "{}: choice violates input rules",
                f.name
            )));
        }
        Ok(())
    }
    fn clean(&self, value: &Value, html: bool) -> std::result::Result<Value, FieldError> {
        let f = &self.field;
        let invalid = || FieldError::new(f.name, "invalid_value");
        let mut value = bind::prepare(f, value, self.trim, self.text_rule)?.into_owned();
        if self.empty_as_null && value == "" {
            value = Value::Null;
        }
        if html {
            if f.nullable && value == "" {
                value = Value::Null;
            } else if f.kind == Kind::Bool {
                value = bind::form_bool(f, &value)?;
            } else if matches!(f.kind, Kind::Pg(_)) {
                value = serde_json::from_str(value.as_str().ok_or_else(invalid)?)
                    .map_err(|_| invalid())?;
            }
        }
        if f.kind == Kind::Float && html && !value.is_null() {
            value = float_input(f, value.as_str().ok_or_else(invalid)?)?;
        }
        if f.numeric_integer && html && !value.is_null() {
            let text = value.as_str().ok_or_else(invalid)?;
            value = f.integer_input(text)?.into();
        }
        if self.json_u32 && !value.is_null() && !f.numeric_integer {
            if !html {
                let Value::Number(number) = value else {
                    return Err(FieldError::new(f.name, "invalid_type"));
                };
                value = Value::String(number.to_string());
            }
            let number = u32::try_from(f.parse_integer(&value)?).map_err(|_| invalid())?;
            return Ok(number.into());
        }
        let decoded = bind::decode(f, &value, self.text_rule)?;
        if decoded.is_null() {
            return Ok(decoded);
        }
        if self.non_negative
            && matches!(f.kind, Kind::WideDecimal { .. })
            && decoded.as_str().is_some_and(|s| s.starts_with('-'))
        {
            return Err(FieldError::new(f.name, "too_small"));
        }
        if self.non_blank && decoded.as_str().is_some_and(|s| s.trim().is_empty()) {
            return Err(invalid());
        }
        if let Some(pattern) = &self.pattern
            && !pattern
                .validator
                .as_ref()
                .is_some_and(|v| v.is_valid(&decoded))
        {
            return Err(invalid());
        }
        if matches!(
            f.kind,
            Kind::Date | Kind::LocalTime | Kind::UtcDateTime | Kind::Decimal { .. }
        ) {
            let scalar = crate::data::scalar(f, decoded.clone()).map_err(|_| invalid())?;
            if self.non_negative && matches!(scalar, crate::data::Scalar::Integer(n) if n < 0) {
                return Err(FieldError::new(f.name, "too_small"));
            }
        }
        Ok(decoded)
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "csrf" | "version" | "selected")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

#[derive(Default, Clone)]
pub struct Form {
    pub(crate) fields: Vec<Input>,
    bindings: model::Bindings,
    formsets: Vec<FormSet>,
    checks: Vec<fn(&Values) -> Result<()>>,
}

impl Form {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn field(mut self, mut input: Input) -> Self {
        input.control.inherit_choices(&input.field);
        self.bindings.register(&input);
        self.fields.push(input);
        self
    }
    /// Add an input-only array of independent rows. Use a standalone form
    /// for HTML or JSON. A formset never saves records on its own.
    pub fn formset(mut self, set: FormSet) -> Self {
        self.formsets.push(set);
        self
    }
    /// Runs after all scalar conversions, row checks and confirmation comparisons.
    pub fn validate_with(mut self, check: fn(&Values) -> Result<()>) -> Self {
        self.checks.push(check);
        self
    }

    pub(crate) fn validate(&self, existing: &[(&str, Kind)]) -> Result<()> {
        if !self.formsets.is_empty() {
            return Err(Error::Schema(
                "formsets require a top-level standalone form".into(),
            ));
        }
        self.validate_fields(existing)
    }

    fn validate_fields(&self, existing: &[(&str, Kind)]) -> Result<()> {
        let mut names = existing
            .iter()
            .map(|(name, _)| *name)
            .collect::<BTreeSet<_>>();
        for input in &self.fields {
            input.validate()?;
            let name = input.field.name;
            if !names.insert(name) {
                return Err(Error::Schema(format!("duplicate input {name}")));
            }
            if let Some(other) = input.confirm
                && (name == other
                    || !(existing
                        .iter()
                        .any(|(n, k)| *n == other && *k == Kind::Text)
                        || self.fields.iter().any(|x| {
                            x.field.name == other
                                && x.field.kind == Kind::Text
                                && x.confirm.is_none()
                                && !x.repeated
                        })))
            {
                return Err(Error::Schema(format!(
                    "invalid confirmation target {other} for {name}"
                )));
            }
        }
        Ok(())
    }
    pub(crate) fn repeated_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.fields
            .iter()
            .filter(|i| i.repeated)
            .map(|i| i.field.name)
    }
    pub(crate) fn blank_control(&self, name: &str, value: &Value) -> Option<bool> {
        self.fields
            .iter()
            .find(|input| input.field.name == name)
            .map(|input| input.blank_control(value))
    }

    pub(crate) fn templates(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.fields
            .iter()
            .chain(self.formsets.iter().flat_map(|s| &s.row.fields))
            .filter_map(|i| i.control.widget)
    }

    pub(crate) fn has_required_inputs(&self) -> bool {
        self.fields.iter().any(|input| input.required)
    }
    pub(crate) fn requires(&self, name: &str) -> bool {
        self.fields
            .iter()
            .any(|i| (i.required && i.field.name == name) || i.confirm == Some(name))
    }
    pub(crate) fn accepts(&self, name: &str) -> bool {
        self.fields.iter().any(|i| i.field.name == name)
    }
    pub(crate) fn confirms(&self, name: &str) -> bool {
        self.fields.iter().any(|i| i.confirm == Some(name))
    }
    pub(crate) fn collect(
        &self,
        fields: &Fields,
        html: bool,
        actor: Option<&Actor>,
        values: &mut Values,
        errors: &mut Vec<FieldError>,
    ) {
        for input in &self.fields {
            let f = &input.field;
            if let Some(value) = fields.get(f.name) {
                // Browsers send empty controls even if the user never
                // touched them. Only a nullable control uses blank for NULL.
                if html
                    && !input.required
                    && !f.nullable
                    && !f.allows_blank()
                    && value.is_string()
                    && input.blank_control(value)
                {
                    continue;
                }
                let allowed = input.control.allowed(actor);
                let clean = |value: &Value| {
                    input
                        .clean(value, html)
                        .and_then(|value| {
                            f.check_input(&value, input.validator)?;
                            allowed(f.name, value)
                        })
                        .map_err(|e| f.input_error(e))
                };
                if input.repeated {
                    let Some(items) = value.as_array() else {
                        errors.push(FieldError::new(f.name, "invalid_type"));
                        continue;
                    };
                    // Plain repeated HTML controls use one item per line.
                    // Custom widgets and selects submit one value per key.
                    let lines;
                    let items = if html && input.textarea_items() {
                        lines = Input::lines(items).map(Value::from).collect::<Vec<_>>();
                        &lines
                    } else {
                        items
                    };
                    let mut normalized = Vec::with_capacity(items.len());
                    for (index, item) in items.iter().enumerate() {
                        match clean(item) {
                            Ok(v) => normalized.push(v),
                            Err(mut e) => {
                                e.path.push(index.to_string());
                                errors.push(e);
                            }
                        }
                    }
                    if items.is_empty() && input.required {
                        errors.push(f.input_error(FieldError::new(f.name, "required")));
                    }
                    values.0.insert(f.name.to_owned(), Value::Array(normalized));
                    continue;
                }
                match clean(value) {
                    Ok(v) => {
                        values.0.insert(f.name.to_owned(), v);
                    }
                    Err(e) => errors.push(e),
                }
            } else if html
                && !input.repeated
                && f.kind == Kind::Bool
                && !input.model_boolean()
                && !f.nullable
                && !input.required
            {
                let unchecked = Value::Bool(false);
                match f.check_input(&unchecked, input.validator) {
                    Ok(()) => {
                        values.0.insert(f.name.into(), unchecked);
                    }
                    Err(err) => errors.push(f.input_error(err)),
                }
            } else if input.required {
                errors.push(f.input_error(FieldError::new(f.name, "required")))
            } else if let Some((source, InputUse::Create(_))) = input.source
                && let Some(error) = source.check_null(f.name, input.validator)
            {
                errors.push(error);
            }
        }
    }
    pub(crate) fn finish(&self, mut values: Values) -> Result<Values> {
        values.1 = self.bindings.clone();
        for input in &self.fields {
            if let Some(other) = input.confirm {
                let field = input.field.name;
                let supplied = values.0.remove(field);
                if supplied.is_none() || supplied.as_ref() != values.get(other) {
                    return Err(Error::field(field, "confirmation_mismatch"));
                }
            }
        }
        for check in &self.checks {
            check(&values)?;
        }
        Ok(values)
    }
    pub(crate) fn validated_values(&self, fields: Fields) -> Values {
        Values(fields, self.bindings.clone())
    }
    pub(crate) fn bind(
        &self,
        fields: &Fields,
        html: bool,
        actor: Option<&Actor>,
    ) -> Result<Values> {
        if let Some(name) = fields
            .keys()
            .find(|n| !self.accepts(n) && !self.accepts_row(n, html))
        {
            return Err(Error::field(name, "unknown_field"));
        }
        let mut errors = vec![];
        let mut values = Values::default();
        self.collect(fields, html, actor, &mut values, &mut errors);
        for set in &self.formsets {
            set.collect(fields, html, actor, &mut values, &mut errors)?;
        }
        if !errors.is_empty() {
            return Err(Error::Validation(errors));
        }
        self.finish(values).map_err(|error| {
            if html {
                self.row_positions(fields, error)
            } else {
                error
            }
        })
    }
    /// Form transports represent empty optional controls differently. Use
    /// one identity for retries without changing the handler's input values.
    pub(crate) fn submission_values(&self, values: &Values) -> Value {
        fn normalize(form: &Form, fields: &mut Fields) {
            for input in &form.fields {
                let f = &input.field;
                if !input.required
                    && !input.model_boolean()
                    && !matches!(input.source, Some((_, InputUse::Update(_))))
                    && fields.get(f.name).is_some_and(|v| {
                        // A submitted blank may override a nonempty default.
                        // Likewise a nullable default can be cleared explicitly.
                        (v.is_null()
                            && !input
                                .source
                                .is_some_and(|(source, _)| !source.implicit_null()))
                            || (v == "" && f.kind != Kind::Binary && !f.allows_blank())
                            || (input.repeated && v.as_array().is_some_and(Vec::is_empty))
                            || (!f.nullable && f.kind == Kind::Bool && v == false)
                    })
                {
                    fields.remove(f.name);
                }
            }
            for group in &form.formsets {
                if let Some(rows) = fields.get_mut(group.name).and_then(Value::as_array_mut) {
                    if rows.is_empty() {
                        fields.remove(group.name);
                    } else {
                        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                            normalize(&group.row, row);
                        }
                    }
                }
            }
        }
        let mut fields = values.0.clone();
        normalize(self, &mut fields);
        let mut payload = Value::Object(fields);
        // Cargo feature unification can enable serde_json's preserve_order.
        payload.sort_all_objects();
        payload
    }

    /// Validate a complete JSON object, including duplicate key detection.
    pub fn json(&self, bytes: &[u8]) -> Result<Values> {
        self.validate_standalone()?;
        self.bind(&input::json(bytes)?, false, None)
    }
    /// Validate URL-encoded data after transport controls have been removed.
    pub fn encoded(&self, bytes: &[u8]) -> Result<Values> {
        self.validate_standalone()?;
        let mut repeated = Repeated::default();
        repeated.include("", self);
        self.bind(
            &input::encoded_with(bytes, |name| repeated.contains(name))?,
            true,
            None,
        )
    }
    pub(crate) fn widgets<'a>(
        &'a self,
        actor: Option<&'a Actor>,
    ) -> impl Iterator<Item = Value> + 'a {
        self.fields.iter().map(move |input| {
            let field = &input.field;
            let confirmed = self.confirms(field.name);
            let widget = match field.kind {
                _ if input.repeated => "lines",
                Kind::Bool if field.nullable || input.required || input.model_boolean() => {
                    "tristate"
                }
                Kind::Bool => "checkbox",
                _ if !field.readable => "password",
                Kind::Pg(_) => "textarea",
                _ if field.multiline => "textarea",
                _ => text_widget(field),
            };
            let mut descriptor = json!({
                "name":field.name, "label":field.label,
                "required":confirmed || (input.required && !field.nullable && !field.allows_blank()),
                "nullable":field.nullable && !confirmed,
                "widget":widget, "write_only":!field.readable, "multiple":input.repeated
            });
            input.control.render(actor, &mut descriptor);
            descriptor
        })
    }
    pub(crate) fn properties(&self, properties: &mut Fields, required: &mut Vec<&'static str>) {
        for i in &self.fields {
            let f = &i.field;
            // A model can supply the same exact bound as positive_i64.
            // Preserve it on the wire even when the handler uses a String.
            let mut schema = if i.positive_i64
                || (i.source.is_some()
                    && !i.json_u32
                    && !f.numeric_integer
                    && f.max.is_none()
                    && f.kind == Kind::Integer
                    && f.min == Some(1))
            {
                let mut schema = spec::scalar_type(Kind::Key, false);
                schema["title"] = f.label.into();
                if f.nullable {
                    schema["type"] = json!(["string", "null"]);
                }
                schema
            } else if i.json_u32 && !f.numeric_integer {
                let mut schema = json!({"type":"integer", "format":"uint32", "title":f.label,
                    "x-integer-token":true,
                    "minimum":f.min.unwrap_or(0).max(0), "maximum":f.max.unwrap_or(i64::MAX).min(i64::from(u32::MAX))});
                if f.nullable {
                    schema["type"] = json!(["integer", "null"]);
                }
                schema
            } else {
                spec::field_type(f, false)
            };
            if i.non_negative {
                // Stronger than the default exclusion of negative zero.
                schema["not"] = json!({"type":"string", "pattern":"^-"});
            }
            if let Some(pattern) = &i.pattern {
                if schema["pattern"].is_string() {
                    schema["allOf"] = json!([{"pattern":pattern.source}]);
                } else {
                    schema["pattern"] = pattern.source.into();
                }
            }
            // Empty-as-null is a transport rule, applied before model validation.
            if i.empty_as_null
                && let Some(properties) = schema.as_object_mut()
            {
                properties.remove("minLength");
            }
            i.control.describe(&mut schema, f.nullable);
            spec::normalized_text(&mut schema, i.trim, i.text_rule);
            if i.empty_as_null
                && matches!(
                    f.text_format,
                    None | Some(crate::data::TextFormat::Choices(_))
                )
            {
                // The binder consumes "" as null before checking choices.
                // Keep finite choices as an enum for generated clients.
                // With trim, the enum applies to the unpadded spelling.
                let path = if schema.get("else").is_some() {
                    "/else/enum"
                } else {
                    "/enum"
                };
                if let Some(Value::Array(choices)) = schema.pointer_mut(path) {
                    choices.push("".into());
                }
            } else if i.empty_as_null {
                // An empty wire string is accepted before the model's value
                // constraints. Preserve those for all nonempty submissions.
                let mut constraints = serde_json::Map::new();
                for key in ["format", "pattern", "enum", "if", "else"] {
                    if let Some(value) = schema.as_object_mut().and_then(|obj| obj.remove(key)) {
                        constraints.insert(key.to_owned(), value);
                    }
                }
                if !constraints.is_empty() {
                    schema["anyOf"] = json!([{"const":""},constraints]);
                }
            }
            if i.empty_as_null {
                schema["x-empty-as-null"] = true.into();
            }
            if i.non_blank {
                let target = if schema["x-custom-normalization"] == true {
                    &mut schema["x-normalized-schema"]
                } else {
                    &mut schema
                };
                if target["pattern"].is_string() && target["pattern"] != spec::NON_BLANK {
                    if let Some(and) = target["allOf"].as_array_mut() {
                        and.push(json!({"pattern":spec::NON_BLANK}));
                    } else {
                        target["allOf"] = json!([{"pattern":spec::NON_BLANK}]);
                    }
                } else {
                    target["pattern"] = spec::NON_BLANK.into();
                }
            }
            if let Some(other) = i.confirm {
                schema["x-confirms"] = other.into();
            }
            if i.json_u32
                && let Some(Value::Array(options)) = schema.get_mut("enum")
            {
                for option in options {
                    if let Some(n) = option.as_str().and_then(|s| s.parse::<u32>().ok()) {
                        *option = n.into();
                    }
                }
            }
            if i.repeated {
                schema = json!({"type":"array","title":f.label,"items":schema});
                if i.required {
                    schema["minItems"] = 1.into();
                }
                if let Some(help) = i.control.help {
                    schema["description"] = help.into();
                }
            }
            properties.insert(f.name.into(), schema);
            if i.required {
                required.push(f.name)
            }
        }
        // A confirmation is always required, non-null, nonempty text.
        // Its target must therefore also be present and have that shape.
        // Resolve it after collecting both model and virtual properties:
        // either one can be the target, in either declaration order.
        for name in self.fields.iter().filter_map(|input| input.confirm) {
            if !required.contains(&name) {
                required.push(name);
            }
            if let Some(field) = properties.get_mut(name) {
                field["type"] = "string".into();
                if field["x-custom-normalization"] == true {
                    field["x-normalized-schema"]["minLength"] = 1.into();
                } else {
                    field["minLength"] = 1.into();
                    if field["x-trim"] == true {
                        field["pattern"] = spec::NON_BLANK.into();
                    }
                }
            }
        }
    }
    pub fn schema(&self) -> Result<Value> {
        self.validate_standalone()?;
        let mut fields = Fields::new();
        let mut required = Vec::new();
        self.properties(&mut fields, &mut required);
        for set in &self.formsets {
            set.describe(&mut fields, &mut required)?;
        }
        let mut schema = json!({"type":"object","properties":fields,"additionalProperties":false});
        if !required.is_empty() {
            schema["required"] = required.into();
        }
        Ok(schema)
    }
}
