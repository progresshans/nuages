//! A JSON handler uses a single schema or form for both documentation and
//! execution. Generated CRUD retains its permission-aware binder.
use super::{Contract, Method, Output};
use crate::{Error, FieldError, Response, Result};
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

/// Input for a custom JSON handler. Supply a schema function or a Form to
/// Route::post, Route::patch or Route::put_replace. The request, including
/// multipart `data`, must be an object. Wrap a list in a field such as
/// `{"entries":[1,2]}`. With a form, Context::input receives cleaned values.
pub struct JsonInput(pub(super) JsonBody);

impl From<crate::Form> for JsonInput {
    fn from(form: crate::Form) -> Self {
        Self(JsonBody::Form {
            form,
            document: Value::Null,
        })
    }
}

impl<F: FnOnce() -> Value> From<F> for JsonInput {
    fn from(generate: F) -> Self {
        Self(JsonBody::declared(generate))
    }
}

pub(crate) enum JsonBody {
    Form {
        form: crate::Form,
        document: Value,
    },
    Declared {
        document: Value,
        validator: Option<Box<Validator>>,
    },
}

impl JsonBody {
    pub(super) fn declared(generate: impl FnOnce() -> Value) -> Self {
        Self::Declared {
            document: generate(),
            validator: None,
        }
    }

    pub(crate) fn document(&self) -> &Value {
        match self {
            Self::Form { document, .. } | Self::Declared { document, .. } => document,
        }
    }

    fn compile(&mut self, name: &str, direction: &str) -> Result<()> {
        match self {
            Self::Form { form, document } => *document = form.schema()?,
            Self::Declared {
                document,
                validator,
            } => {
                let compiled = jsonschema::draft202012::options()
                    .with_retriever(LocalOnly)
                    .should_validate_formats(false)
                    .build(document)
                    .map_err(|e| {
                        let path = e.instance_path();
                        Error::Schema(format!(
                            "{name}: invalid {direction} JSON schema at {path}. Check the constraints and local references"
                        ))
                    })?;
                *validator = Some(Box::new(compiled));
            }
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
        Kind::MinLength { limit: 1 } => "blank",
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
    pub(super) fn validate_input(&self, name: &str, body: super::BodyKind) -> Result<()> {
        if self.body_limit == Some(0)
            || self.read_timeout.is_some_and(|d| d.is_zero())
            || (self.input.is_none()
                && body != super::BodyKind::Form
                && (self.body_limit.is_some() || self.read_timeout.is_some()))
        {
            return Err(Error::Schema(format!(
                "{name}: request limits require a declared input body and positive values"
            )));
        }
        // Both a JSON request and the data part of a multipart request are
        // parsed into an object. Only reject explicit root exclusions here;
        // references and composed schemas remain the validator's job.
        if self.method == Method::POST
            && let Some(input) = &self.input
        {
            let schema = input.document();
            let allows_object = match schema.get("type") {
                Some(Value::String(kind)) => kind == "object",
                Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == "object"),
                _ => schema.as_bool() != Some(false),
            };
            if !allows_object {
                return Err(Error::Schema(format!(
                    "{name} POST: request data must allow a JSON object. Wrap arrays or scalars in a named field"
                )));
            }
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
        // A handwritten list can return any Response, even though its
        // public shape comes from the mounted projection. Compile that
        // exact contract once and reuse the ordinary JSON response check.
        match &self.output {
            Output::List(fields) => {
                self.output = Output::Json(JsonBody::declared(|| crate::spec::page(fields)));
            }
            Output::Cursor(fields) => {
                self.output = Output::Json(JsonBody::declared(|| crate::spec::cursor_page(fields)));
            }
            _ => {}
        }
        if let Output::Json(output) = &mut self.output {
            output.compile(name, "response")?;
        }
        Ok(())
    }

    pub(crate) fn bind_input(&self, ctx: &mut crate::Context) -> Result<()> {
        let validator = match &self.input {
            None => return Ok(()),
            Some(JsonBody::Form { form, .. }) => {
                ctx.data = form.bind(&ctx.data, false, ctx.actor())?.0;
                return Ok(());
            }
            Some(JsonBody::Declared { validator, .. }) => {
                validator.as_ref().ok_or(Error::Internal)?
            }
        };
        let document = Value::Object(std::mem::take(&mut ctx.data));
        validator.validate(&document).map_err(invalid_input)?;
        if let Value::Object(fields) = document {
            ctx.data = fields;
        }
        Ok(())
    }

    pub(crate) fn check_response(&self, response: &Response) -> Result<()> {
        let status = response.0.status();
        if !status.is_success() {
            return Ok(());
        }
        if let Output::Download(mime) = &self.output {
            use axum::http::header;
            let headers = response.0.headers();
            let actual = headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(';').next());
            if status.as_u16() != 200
                || !headers.contains_key(header::CONTENT_DISPOSITION)
                || actual != Some(*mime)
            {
                return Err(Error::Internal);
            }
            return Ok(());
        }
        let Output::Json(JsonBody::Declared { validator, .. }) = &self.output else {
            return Ok(());
        };
        let expected =
            status == axum::http::StatusCode::OK || self.additional_success() == Some(status);
        let value = response.json_value().ok_or(Error::Internal)?;
        if !expected || !validator.as_ref().is_some_and(|v| v.is_valid(value)) {
            return Err(Error::Internal);
        }
        Ok(())
    }
}
