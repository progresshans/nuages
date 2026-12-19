use serde_json::{Value, json};

use super::{FieldAccess, Policy, Resource};
use crate::{
    Error, FieldError, Result,
    auth::Actor,
    data::{Assignment, Field, Kind, Revision},
    input::{self, Fields},
};

pub(super) fn expected(input: &Fields, form: bool, name: Option<&str>) -> Result<Option<Revision>> {
    let Some(name) = name else { return Ok(None) };
    let value = input
        .get(name)
        .ok_or_else(|| Error::field(name, "required"))?;
    let number = if form {
        value.as_str().and_then(|s| input::positive_int(s).ok())
    } else {
        value.as_i64()
    };
    let version = number
        .and_then(|n| Revision::new(n).ok())
        .ok_or_else(|| Error::field(name, "invalid_version"))?;
    Ok(Some(version))
}

fn accepts<M>(field: &Field, fields: &FieldAccess<M>, create: bool) -> bool {
    fields.permits(field) && (if create { field.create } else { field.update })
}

// Browsers normalize textarea line endings during form submission. Compare
// logical breaks without losing a trailing newline or allocating a second copy.
fn form_chars(text: &str) -> impl Iterator<Item = char> {
    let mut chars = text.chars().peekable();
    std::iter::from_fn(move || match chars.next()? {
        '\r' => {
            let _ = chars.next_if_eq(&'\n');
            Some('\n')
        }
        ch => Some(ch),
    })
}

fn decode(field: &Field, value: &Value, form: bool) -> std::result::Result<Value, FieldError> {
    let fail = |code| FieldError::new(field.name, code);
    if value.is_null() {
        return if field.nullable {
            Ok(Value::Null)
        } else {
            Err(fail("required"))
        };
    }
    match field.kind {
        Kind::Text => {
            let s = value.as_str().ok_or_else(|| fail("invalid_type"))?;
            if s.is_empty() && !field.nullable {
                return Err(fail("blank"));
            }
            if s.contains('\0') {
                return Err(fail("invalid_value"));
            }
            if let Some(limit) = field.max_len
                && s.chars().count() > limit
            {
                return Err(fail("too_long").with_params(json!({"max":limit})));
            }
        }
        Kind::Integer => {
            field.parse_integer(value)?;
        }
        Kind::Bool if form => {
            return match value.as_str() {
                Some("on" | "true" | "1") => Ok(Value::Bool(true)),
                Some("false" | "0") => Ok(Value::Bool(false)),
                _ => Err(fail("invalid_type")),
            };
        }
        Kind::Bool if value.is_boolean() => {}
        Kind::Ref
            if value
                .as_str()
                .is_some_and(|s| input::positive_int(s).is_ok()) => {}
        _ => return Err(fail("invalid_type")),
    }
    Ok(value.clone())
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// An unauthorized name fails the *whole* change before we validate values.
    /// A submitted secret or a hidden column never appears in a field error.
    pub(super) fn bind(
        actor: &Actor,
        row: Option<&M>,
        input: &Fields,
        form: bool,
    ) -> Result<Vec<Assignment<M>>> {
        let create = row.is_none();
        let fields = Self::access(Some(actor), row);
        if input.keys().any(|key| {
            !M::FIELDS.iter().any(|f| {
                if !create && f.kind == Kind::Revision {
                    key == if form { "version" } else { f.name }
                } else {
                    f.name == key && accepts(f, &fields, create)
                }
            })
        }) {
            return Err(Error::Forbidden);
        }
        let mut errors = vec![];
        let mut values = vec![];
        for f in M::FIELDS {
            if create && f.from_actor {
                values.push(M::assignment(f, Value::String(actor.id.to_string()))?);
            }
            if !accepts(f, &fields, create) {
                continue;
            }
            let Some(value) = input.get(f.name) else {
                if form && f.kind == Kind::Bool {
                    values.push(M::assignment(f, Value::Bool(false))?);
                } else if (create || form) && f.required_on_create() {
                    errors.push(FieldError::new(f.name, "required"));
                }
                continue;
            };
            // Preserve the stored bytes before length validation. A value at
            // max_len must not become invalid just because LF became CRLF.
            let original = if form
                && f.readable
                && f.kind == Kind::Text
                && let Some(text) = value.as_str().filter(|s| s.contains(['\r', '\n']))
            {
                row.map(|model| model.value(f)).filter(|old| {
                    old.as_str()
                        .is_some_and(|s| form_chars(s).eq(form_chars(text)))
                })
            } else {
                None
            };
            match decode(f, original.as_ref().unwrap_or(value), form) {
                Ok(v) => values.push(M::assignment(f, v)?),
                Err(e) => errors.push(e),
            }
        }
        if !errors.is_empty() {
            return Err(Error::Validation(errors));
        }
        if !create && values.is_empty() {
            return Err(Error::field("", "empty_change"));
        }
        Ok(values)
    }

    pub(super) fn form_fields(actor: &Actor, row: Option<&M>) -> Vec<Value> {
        let mask = Self::access(Some(actor), row);
        M::FIELDS
            .iter()
            .filter(|f| accepts(f, &mask, row.is_none()))
            .map(|f| {
                let initial = if f.readable {
                    row.map(|m| m.value(f))
                        .or_else(|| f.default.map(Value::Bool))
                } else {
                    None
                };
                let multiline = f.multiline
                    || initial
                        .as_ref()
                        .and_then(Value::as_str)
                        .is_some_and(|text| text.contains(['\r', '\n']));
                let widget = match f.kind {
                    Kind::Bool => "checkbox",
                    _ if !f.readable => "password",
                    Kind::Text if multiline => "textarea",
                    _ => "text",
                };
                json!({"name":f.name, "widget":widget,"label":(f.label!=f.name).then_some(f.label),
                "initial":initial, "required":f.required_on_create() && f.kind!=Kind::Bool})
            })
            .collect()
    }
}
