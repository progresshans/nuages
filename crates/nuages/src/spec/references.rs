//! A standalone JSON body is a schema resource. After embedding in OpenAPI,
//! its local pointer fragments would otherwise address the API document.
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::Value;

const TOKEN: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub(super) fn embed(operation: &mut Value, path: &str, method: &str) {
    // The request validator and each successful response keep independent
    // roots even when all three are derived from the same Rust type.
    let token = path.replace('~', "~0").replace('/', "~1");
    let token = utf8_percent_encode(&token, TOKEN);
    for slot in [
        "/requestBody/content/application~1json/schema",
        #[cfg(feature = "images")]
        "/requestBody/content/multipart~1form-data/schema/properties/data",
    ] {
        if let Some(schema) = operation.pointer_mut(slot) {
            relocate(schema, &format!("#/paths/{token}/{method}{slot}"));
        }
    }
    // Visit the actual success contracts. Each status has its own root,
    // even if several of them share the same Rust response type.
    if let Some(responses) = operation
        .get_mut("responses")
        .and_then(Value::as_object_mut)
    {
        for (status, response) in responses {
            if status.starts_with('2')
                && let Some(schema) = response.pointer_mut("/content/application~1json/schema")
            {
                relocate(
                    schema,
                    &format!(
                        "#/paths/{token}/{method}/responses/{status}/content/application~1json/schema"
                    ),
                );
            }
        }
    }
}

// Traverse schema positions only. A property can itself be named "$ref",
// and examples, defaults, enums and arbitrary metadata can contain literal
// JSON objects that look like references.
fn relocate(schema: &mut Value, base: &str) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    // A nested resource establishes its own reference base.
    if object.contains_key("$id") {
        return;
    }
    for (name, value) in object {
        match name.as_str() {
            "$ref" | "$dynamicRef" => {
                if let Some(reference) = value.as_str()
                    && let Some(fragment) = reference.strip_prefix('#')
                    && (fragment.is_empty()
                        || fragment.starts_with('/')
                        || fragment.starts_with("%2f")
                        || fragment.starts_with("%2F"))
                {
                    *value = format!("{base}{fragment}").into();
                }
            }
            "properties" | "patternProperties" | "dependentSchemas" | "$defs" | "definitions" => {
                if let Some(children) = value.as_object_mut() {
                    for child in children.values_mut() {
                        relocate(child, base);
                    }
                }
            }
            "prefixItems" | "allOf" | "anyOf" | "oneOf" => {
                if let Some(children) = value.as_array_mut() {
                    for child in children {
                        relocate(child, base);
                    }
                }
            }
            "items"
            | "additionalProperties"
            | "propertyNames"
            | "not"
            | "if"
            | "then"
            | "else"
            | "contains"
            | "contentSchema"
            | "unevaluatedItems"
            | "unevaluatedProperties" => relocate(value, base),
            _ => {}
        }
    }
}
