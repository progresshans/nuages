//! Standalone inputs and fields selected from a model share scalar
//! conversion and field errors. Selecting a field grants no storage access.
use std::collections::BTreeSet;

use crate::{
    Error, FieldError, Result,
    data::{Column, Field, Kind, Model},
    input::{self, Fields},
    resource::bind,
    spec,
};
use serde_json::{Value, json};

/// Validated external input names. Kept out of Debug and Serialize so a
/// password or invitation cannot be accidentally echoed as an entire record.
#[derive(Default)]
pub struct Values(pub(crate) Fields);

impl Values {
    /// Distinguish omission (None) from an explicit null (Some(Value::Null)).
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }
    pub fn text(&self, name: &str) -> Result<&str> {
        self.get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| Error::field(name, "required"))
    }
    pub fn integer(&self, name: &str) -> Result<i64> {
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

/// One input to a form or a resource operation. An optional input may be
/// omitted. Use `nullable` to also allow an explicit null.
#[derive(Clone)]
pub struct Input {
    source: Option<(&'static Field, bool)>,
    pub(crate) field: Field,
    required: bool,
    trim: bool,
    confirm: Option<&'static str>,
}
impl Input {
    fn new(name: &'static str, kind: Kind) -> Self {
        Self {
            source: None,
            field: Field {
                name,
                column: name,
                kind,
                nullable: false,
                unique: false,
                default: None,
                literal_default: None,
                max_len: None,
                min: None,
                target: None,
                target_columns: &[],
                on_delete: None,
                from_actor: false,
                label: name,
                multiline: false,
                readable: true,
                create: true,
                update: true,
                related: &[],
            },
            required: false,
            trim: false,
            confirm: None,
        }
    }
    /// Copy one declared scalar create input, including its label, limits,
    /// nullability and whether omission is allowed. No default is disclosed.
    pub fn for_create<M: Model, T>(column: Column<M, T>) -> Self {
        Self::from_column(column.field(), true)
    }

    /// Copy a scalar update input. Omission is allowed unless required() is
    /// added. A missing value remains distinct from an explicit null.
    pub fn for_update<M: Model, T>(column: Column<M, T>) -> Self {
        Self::from_column(column.field(), false)
    }

    fn from_column(source: &'static Field, create: bool) -> Self {
        let mut input = Self::new(source.name, source.kind);
        input.source = Some((source, create));
        input.required = create && source.required_on_create();
        input.field.label = source.label;
        input.field.multiline = source.multiline;
        input.field.max_len = source.max_len;
        input.field.min = source.min;
        input.field.nullable = source.nullable;
        input.field.readable = source.readable;
        input
    }

    pub fn text(name: &'static str) -> Self {
        Self::new(name, Kind::Text)
    }
    pub fn integer(name: &'static str) -> Self {
        Self::new(name, Kind::Integer)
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
    pub fn label(mut self, label: &'static str) -> Self {
        self.field.label = label;
        self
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
    fn validate(&self) -> Result<()> {
        let f = &self.field;
        if let Some((source, create)) = self.source {
            let allowed = if create { source.create } else { source.update };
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
            || f.label.trim().is_empty()
            || f.max_len == Some(0)
            || (f.min.is_some() && f.kind != Kind::Integer)
            || ((self.trim || f.multiline || f.max_len.is_some() || !f.readable)
                && f.kind != Kind::Text)
            || (!f.readable && (self.trim || f.multiline || f.nullable))
            || (matches!(f.kind, Kind::Decimal { .. }) && f.kind.encoded_range().is_err())
        {
            return Err(Error::Schema(format!(
                "invalid form options for {}",
                f.name
            )));
        }
        Ok(())
    }
    fn clean(&self, value: &Value, html: bool) -> std::result::Result<Value, FieldError> {
        let f = &self.field;
        let invalid = || FieldError::new(f.name, "invalid_value");
        let mut value = value.clone();
        if self.trim
            && let Value::String(s) = &mut value
        {
            *s = s.trim().to_string();
        }
        if html {
            if f.nullable && value == "" {
                value = Value::Null;
            } else if f.kind == Kind::Bool {
                value = bind::form_bool(f, &value)?;
            }
        }
        let decoded = bind::decode(f, &value)?;
        if decoded.is_null() {
            return Ok(decoded);
        }
        if matches!(
            f.kind,
            Kind::Date | Kind::LocalTime | Kind::UtcDateTime | Kind::Decimal { .. }
        ) {
            crate::data::scalar(f, decoded.clone()).map_err(|_| invalid())?;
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
    checks: Vec<fn(&Values) -> Result<()>>,
}

impl Form {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn field(mut self, input: Input) -> Self {
        self.fields.push(input);
        self
    }
    /// Runs after all scalar conversions and confirmation comparisons.
    pub fn validate_with(mut self, check: fn(&Values) -> Result<()>) -> Self {
        self.checks.push(check);
        self
    }

    pub(crate) fn validate(&self, existing: &[(&str, Kind)]) -> Result<()> {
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
                        })))
            {
                return Err(Error::Schema(format!(
                    "invalid confirmation target {other} for {name}"
                )));
            }
        }
        Ok(())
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
                    && value
                        .as_str()
                        .is_some_and(|s| s.is_empty() || (input.trim && s.trim().is_empty()))
                {
                    continue;
                }
                match input.clean(value, html) {
                    Ok(v) => {
                        values.0.insert(f.name.to_owned(), v);
                    }
                    Err(e) => errors.push(e),
                }
            } else if html && f.kind == Kind::Bool && !f.nullable && !input.required {
                values.0.insert(f.name.into(), false.into());
            } else if input.required {
                errors.push(FieldError::new(f.name, "required"))
            }
        }
    }
    pub(crate) fn finish(&self, mut values: Values) -> Result<Values> {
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
    pub(crate) fn bind(&self, fields: &Fields, html: bool) -> Result<Values> {
        if fields.keys().any(|n| !self.accepts(n)) {
            return Err(Error::field("", "invalid_input"));
        }
        let mut errors = vec![];
        let mut values = Values::default();
        self.collect(fields, html, &mut values, &mut errors);
        if !errors.is_empty() {
            return Err(Error::Validation(errors));
        }
        self.finish(values)
    }
    /// Validate a complete JSON object, including duplicate key detection.
    pub fn json(&self, bytes: &[u8]) -> Result<Values> {
        self.validate(&[])?;
        self.bind(&input::json(bytes)?, false)
    }
    /// Validate URL-encoded data after transport controls have been removed.
    pub fn encoded(&self, bytes: &[u8]) -> Result<Values> {
        self.validate(&[])?;
        self.bind(&input::encoded(bytes, None)?, true)
    }
    pub(crate) fn widgets(&self) -> impl Iterator<Item = Value> + '_ {
        self.fields.iter().map(|input| {
            let field = &input.field;
            let confirmed = self.confirms(field.name);
            let widget = match field.kind {
                Kind::Bool if field.nullable || input.required => "tristate",
                Kind::Bool => "checkbox",
                _ if !field.readable => "password",
                _ if field.multiline => "textarea",
                _ => "text",
            };
            json!({
                "name":field.name, "label":field.label,
                "required":confirmed || (input.required && !field.nullable),
                "nullable":field.nullable && !confirmed,
                "widget":widget, "write_only":!field.readable
            })
        })
    }
    pub(crate) fn properties(&self, properties: &mut Fields, required: &mut Vec<&'static str>) {
        for i in &self.fields {
            let f = &i.field;
            let mut schema = spec::field_type(f, false);
            if i.trim {
                schema["x-trim"] = true.into();
            }
            if let Some(other) = i.confirm {
                schema["x-confirms"] = other.into();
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
                field["minLength"] = 1.into();
            }
        }
    }
    pub fn schema(&self) -> Result<Value> {
        self.validate(&[])?;
        let mut fields = Fields::new();
        let mut required = Vec::new();
        self.properties(&mut fields, &mut required);
        let mut schema = json!({"type":"object","properties":fields,"additionalProperties":false});
        if !required.is_empty() {
            schema["required"] = required.into();
        }
        Ok(schema)
    }
}
