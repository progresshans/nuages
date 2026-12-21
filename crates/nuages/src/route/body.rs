//! PATCH and replacement PUT use the same closed set of input names in
//! dispatch and OpenAPI. Field values still belong to the handler's input
//! type and application validation. Never inject defaults into a PATCH.
use super::{Contract, Method};
use crate::{Error, Result, input::Fields};
use std::collections::BTreeSet;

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

    pub(crate) fn bind_input(&self, values: &Fields) -> Result<()> {
        if !matches!(self.method, Method::PATCH | Method::PUT) {
            return Ok(());
        }
        let schema = self.input.as_ref().ok_or(Error::Internal)?;
        for name in values.keys() {
            if schema["properties"].get(name).is_none() {
                return Err(Error::field(name, "unknown_field"));
            }
        }
        if let Some(required) = schema["required"].as_array() {
            for field in required {
                let name = field.as_str().ok_or(Error::Internal)?;
                if !values.contains_key(name) {
                    return Err(Error::field(name, "required"));
                }
            }
        }
        let count = values.len() as u64;
        if schema["minProperties"].as_u64().is_some_and(|n| count < n)
            || schema["maxProperties"].as_u64().is_some_and(|n| count > n)
        {
            return Err(Error::field("", "invalid_input"));
        }
        Ok(())
    }
}
