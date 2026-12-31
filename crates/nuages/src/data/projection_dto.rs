//! Runtime for the optional response implementation of `projection!`.
//! Public for macro expansion, including applications with a renamed crate.

use super::Field;
use crate::spec;
pub use schemars::{JsonSchema, Schema, SchemaGenerator};
pub use serde::{Serialize, Serializer, ser::SerializeStruct};
use serde_json::{Map, json};

/// The field's storage codec remains authoritative for scalar values.
/// Display conversions generally supply text without storage constraints.
pub fn scalar(field: &Field, display: bool) -> serde_json::Value {
    if !display {
        spec::field_type(field, true)
    } else {
        json!({"type": "string"})
    }
}

/// Preserve the caller's reference registry, nullable children and array items.
pub fn nested<T: JsonSchema>(generator: &mut SchemaGenerator) -> serde_json::Value {
    generator.subschema_for::<T>().to_value()
}

/// A typed result always includes every selected field. A nullable
/// column is still required, and its value follows the storage codec.
pub fn schema<const N: usize>(fields: [(&str, serde_json::Value); N]) -> Schema {
    let mut properties = Map::new();
    let mut required = Vec::with_capacity(N);
    for (name, value) in fields {
        properties.insert(name.to_owned(), value);
        required.push(name);
    }
    Schema::try_from(json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    }))
    .expect("A projection schema is an object")
}
