//! Runtime for the optional response implementation of `projection!`.
//! Public for macro expansion, including applications with a renamed crate.

use super::Field;
use crate::spec;
pub use schemars::{JsonSchema, Schema, SchemaGenerator};
pub use serde::{Serialize, Serializer, ser::SerializeStruct};
use serde_json::{Map, json};

/// A typed result always includes every selected field. A nullable
/// column is still required, and its value follows the storage codec.
pub fn schema(fields: &[(&Field, &str, bool)]) -> Schema {
    let mut properties = Map::new();
    let mut required = Vec::with_capacity(fields.len());
    for &(field, name, display) in fields {
        // Display converts the value before serialization. The storage
        // format and its validation constraints no longer describe it.
        let value = if display {
            json!({"type": "string"})
        } else {
            spec::field_type(field, true)
        };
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
