//! Runtime for the optional response implementation of `projection!`.
//! Public for macro expansion, including applications with a renamed crate.

use super::Field;
use crate::spec;
pub use schemars::{JsonSchema, Schema, SchemaGenerator};
pub use serde::{Serialize, Serializer, ser::SerializeStruct};
use serde_json::{Map, json};

/// A typed result always includes every selected field. A nullable
/// column is still required, and its value follows the storage codec.
pub fn schema(fields: &[&Field]) -> Schema {
    let mut properties = Map::new();
    let mut required = Vec::with_capacity(fields.len());
    for field in fields {
        properties.insert(field.name.to_owned(), spec::field_type(field, true));
        required.push(field.name);
    }
    Schema::try_from(json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    }))
    .expect("A projection schema is an object")
}
