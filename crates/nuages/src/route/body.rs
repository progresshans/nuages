//! Applications supply one schema for the API and for execution. FormView
//! already cleans and validates its own input. Resource CRUD has its own
//! permission-aware binder, so neither input is walked twice.
use super::{Contract, Method, Output, SchemaFn};
use crate::{Error, FieldError, Response, Result, input::Fields};
use jsonschema::{Validator, error::ValidationErrorKind};
use serde_json::{Value, json};
use std::collections::BTreeSet;

// Keep schema compilation local even when the final application enables
// HTTP or file resolvers on another dependency on jsonschema.
struct LocalOnly;
impl jsonschema::Retrieve for LocalOnly {
    fn retrieve(
        &self,
        _: &jsonschema::Uri<String>,
    ) -> std::result::Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Err("external schema references are disabled".into())
    }
}

pub(crate) enum JsonBody {
    Form(Value),
    Declared {
        document: Value,
        validator: Option<Box<Validator>>,
    },
}

impl JsonBody {
    pub(super) fn declared(generate: SchemaFn) -> Self {
        Self::Declared {
            document: generate(),
            validator: None,
        }
    }

    pub(crate) fn document(&self) -> &Value {
        match self {
            Self::Form(document) | Self::Declared { document, .. } => document,
        }
    }

    fn compile(&mut self, name: &str, direction: &str) -> Result<()> {
        if let Self::Declared {
            document,
            validator,
        } = self
        {
            let compiled = jsonschema::draft202012::options()
                .with_retriever(LocalOnly)
                .should_validate_formats(false)
                .build(document)
                .map_err(|e| Error::Schema(format!(
                    "{name}: invalid {direction} JSON schema at {}. Check the declared constraints and local references",
                    e.instance_path()
                )))?;
            *validator = Some(Box::new(compiled));
        }
        Ok(())
    }
}

// Reuse the framework's public field paths and stable error codes. Never put
// the rejected value or a validator's formatted exception in an API error.
fn invalid_input(error: jsonschema::ValidationError<'_>) -> Error {
    use ValidationErrorKind as Kind;
    let mut path = error
        .instance_path()
        .segments()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    let mut params = json!({});
    let code = match error.kind() {
        Kind::Required { property } => {
            if let Some(key) = property.as_str() {
                path.push(key.into());
            }
            "required"
        }
        Kind::AdditionalProperties { unexpected } | Kind::UnevaluatedProperties { unexpected } => {
            if let Some(key) = unexpected.first() {
                path.push(key.clone());
            }
            "unknown_field"
        }
        Kind::Type { .. } => "invalid_type",
        Kind::MinLength { limit: 1 } => "required",
        Kind::MaxLength { limit } => {
            params = json!({"max":limit});
            "too_long"
        }
        Kind::MinProperties { .. } | Kind::MaxProperties { .. } => "invalid_input",
        _ => "invalid_value",
    };
    Error::Validation(vec![FieldError { path, code, params }])
}

impl Contract {
    pub(super) fn validate_input(&self, name: &str) -> Result<()> {
        if self.body_limit == Some(0)
            || self.read_timeout.is_some_and(|d| d.is_zero())
            || (self.input.is_none() && (self.body_limit.is_some() || self.read_timeout.is_some()))
        {
            return Err(Error::Schema(format!(
                "{name}: request limits require a declared input body and positive values"
            )));
        }
        if !matches!(self.method, Method::PATCH | Method::PUT) {
            return Ok(());
        }
        let invalid = |why: &str| Error::Schema(format!("{name} {}: {why}", self.method));
        let schema = self
            .input
            .as_ref()
            .map(JsonBody::document)
            .ok_or_else(|| invalid("missing JSON schema"))?;
        let fields = schema["properties"]
            .as_object()
            .filter(|p| !p.is_empty())
            .ok_or_else(|| {
                invalid("declare each writable field in a nonempty properties object")
            })?;
        if schema["type"] != "object"
            || schema["additionalProperties"] != false
            || schema.get("patternProperties").is_some()
        {
            return Err(invalid(
                "use type object with additionalProperties false and explicit property names",
            ));
        }
        for (key, field) in fields {
            if key.is_empty()
                || key.contains('\0')
                || !field.is_object()
                || field["readOnly"] == true
            {
                return Err(invalid(
                    "each property must name a writable field with an input schema",
                ));
            }
        }
        let mut required = BTreeSet::new();
        if let Some(keys) = schema.get("required") {
            for item in keys
                .as_array()
                .ok_or_else(|| invalid("required must be an array"))?
            {
                let key = item
                    .as_str()
                    .ok_or_else(|| invalid("expected a property name in required"))?;
                if !fields.contains_key(key) || !required.insert(key) {
                    return Err(invalid(
                        "required must contain distinct, declared property names",
                    ));
                }
            }
        }
        if self.method == Method::PUT && required.len() != fields.len() {
            return Err(invalid(
                "put_replace requires every property in required, including nullable fields",
            ));
        }
        let count = |key: &str, fallback: u64| match schema.get(key) {
            Some(value) => value
                .as_u64()
                .ok_or_else(|| invalid("invalid property count")),
            None => Ok(fallback),
        };
        if count("minProperties", 0)?.max(required.len() as u64)
            > count("maxProperties", u64::MAX)?.min(fields.len() as u64)
        {
            return Err(invalid(
                "property limits conflict with the field declarations",
            ));
        }
        Ok(())
    }

    pub(super) fn compile_bodies(&mut self, name: &str) -> Result<()> {
        if let Some(input) = &mut self.input {
            input.compile(name, "request")?;
        }
        if let Output::Json(output) = &mut self.output {
            output.compile(name, "response")?;
        }
        Ok(())
    }

    pub(crate) fn bind_input(&self, values: &mut Fields) -> Result<()> {
        let Some(JsonBody::Declared { validator, .. }) = &self.input else {
            return Ok(());
        };
        let validator = validator.as_ref().ok_or(Error::Internal)?;
        let document = Value::Object(std::mem::take(values));
        validator.validate(&document).map_err(invalid_input)?;
        if let Value::Object(fields) = document {
            *values = fields;
        }
        Ok(())
    }

    pub(crate) fn check_response(&self, response: &Response) -> Result<()> {
        let Output::Json(JsonBody::Declared { validator, .. }) = &self.output else {
            return Ok(());
        };
        let status = response.0.status();
        if !status.is_success() {
            return Ok(());
        }
        let expected = status.as_u16() == 200 || (self.created && status.as_u16() == 201);
        let value = response.json_value().ok_or(Error::Internal)?;
        if !expected || !validator.as_ref().is_some_and(|v| v.is_valid(value)) {
            return Err(Error::Internal);
        }
        Ok(())
    }
}
