//! JSON text shared by application documents, storage reads and request input.
use std::{fmt, str::FromStr};

use serde::de::DeserializeOwned;
use serde_json::{Deserializer, Map, Number, Value};

use crate::{Error, Result};

mod edit;
pub use edit::{JsonField, JsonPatch, JsonPath};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum JsonSegment {
    Key(String),
    Index(u32),
}

// Match serde_json's default limit on recursively decoded containers. Its
// 128th opening bracket is rejected before descending into the next level.
pub(super) const MAX_DEPTH: usize = 127;
const TOO_DEEP: Error = Error::Invalid("JSON nesting limit exceeded");
const INVALID: Error = Error::Invalid("invalid JSON document");

/// One complete JSON value, including scalars and JSON `null`.
///
/// Parse untrusted text directly as `JsonDocument`. Duplicate object keys are
/// rejected after processing escapes, including inside arrays. Numbers retain
/// arbitrary precision. Whitespace, key order and exponent spelling may change
/// on output. At most 127 enclosing arrays and objects are supported.
#[derive(Debug, Clone, PartialEq)]
pub struct JsonDocument(Value);

impl JsonDocument {
    /// Take an existing value. Duplicate keys or precision already lost by a
    /// previous conversion cannot be recovered at this point.
    pub fn from_value(value: Value) -> Result<Self> {
        validate(&value, MAX_DEPTH)?;
        Ok(Self(value))
    }

    // Nullable columns reserve a bare null for SQL NULL. The envelope is
    // unambiguous even when the document itself contains a "value" key.
    pub(crate) fn wrap(value: Value) -> Value {
        Value::Object(Map::from_iter([("value".into(), value)]))
    }
    pub(crate) fn unwrap_wire(value: Value, nullable: bool) -> Result<Self> {
        if !nullable {
            return Self::from_value(value);
        }
        if let Value::Object(mut map) = value
            && map.len() == 1
            && let Some(inner) = map.remove("value")
        {
            return Self::from_value(inner);
        }
        Err(INVALID)
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }

    pub fn into_value(self) -> Value {
        self.0
    }

    pub(crate) fn from_slice(bytes: &[u8]) -> Result<Self> {
        let mut input = Input(bytes);
        let value = input.value(MAX_DEPTH)?;
        if input.peek().is_some() {
            return Err(INVALID);
        }
        Ok(Self(value))
    }
}

impl serde::Serialize for JsonDocument {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl FromStr for JsonDocument {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        Self::from_slice(text.as_bytes())
    }
}

impl fmt::Display for JsonDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

fn validate(value: &Value, remaining: usize) -> Result<()> {
    match value {
        Value::Object(_) | Value::Array(_) if remaining == 0 => Err(TOO_DEEP),
        Value::Object(map) => map.values().try_for_each(|v| validate(v, remaining - 1)),
        Value::Array(items) => items.iter().try_for_each(|v| validate(v, remaining - 1)),
        // Arbitrary-precision Number stores text which is emitted verbatim.
        Value::Number(n) => n
            .as_str()
            .parse::<Number>()
            .map(|_| ())
            .map_err(|_| INVALID),
        _ => Ok(()),
    }
}

// With arbitrary_precision, Value::deserialize interprets certain *object
// keys* as private number markers. Only hand scalar tokens to serde_json.
// Reading container delimiters here also lets us check each decoded key
// before insertion without relying on any private marker names or visitors.
struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn peek(&mut self) -> Option<u8> {
        while let [b' ' | b'\t' | b'\r' | b'\n', rest @ ..] = self.0 {
            self.0 = rest;
        }
        self.0.first().copied()
    }

    fn take(&mut self, delimiter: u8) -> bool {
        if self.peek() != Some(delimiter) {
            return false;
        }
        self.0 = &self.0[1..];
        true
    }

    fn token<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut tokens = Deserializer::from_slice(self.0).into_iter::<T>();
        let value = tokens.next().ok_or(INVALID)?.map_err(|_| INVALID)?;
        self.0 = &self.0[tokens.byte_offset()..];
        Ok(value)
    }

    fn elements(&mut self, end: u8, mut read: impl FnMut(&mut Self) -> Result<()>) -> Result<()> {
        self.0 = &self.0[1..];
        if self.take(end) {
            return Ok(());
        }
        loop {
            read(self)?;
            if self.take(end) {
                return Ok(());
            }
            if !self.take(b',') {
                return Err(INVALID);
            }
        }
    }

    fn value(&mut self, remaining: usize) -> Result<Value> {
        match self.peek() {
            Some(b'{' | b'[') if remaining == 0 => Err(TOO_DEEP),
            Some(b'{') => {
                let mut fields = Map::new();
                self.elements(b'}', |input| {
                    let key = input.token::<String>()?;
                    if !input.take(b':') {
                        return Err(INVALID);
                    }
                    if fields.contains_key(&key) {
                        return Err(Error::Invalid("duplicate JSON key"));
                    }
                    fields.insert(key, input.value(remaining - 1)?);
                    Ok(())
                })?;
                Ok(Value::Object(fields))
            }
            Some(b'[') => {
                let mut items = Vec::new();
                self.elements(b']', |input| {
                    items.push(input.value(remaining - 1)?);
                    Ok(())
                })?;
                Ok(Value::Array(items))
            }
            Some(b'"' | b'n' | b't' | b'f' | b'-' | b'0'..=b'9') => self.token(),
            _ => Err(INVALID),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn documents_include_scalars_and_json_null() -> Result<()> {
        for value in [
            json!(null),
            json!(false),
            json!(""),
            json!({}),
            json!([]),
            json!("\0"),
        ] {
            let document = JsonDocument::from_value(value.clone())?;
            assert_eq!(
                document.to_string().parse::<JsonDocument>()?.into_value(),
                value
            );
        }
        Ok(())
    }

    #[test]
    fn numbers_keep_precision_and_marker_keys_remain_data() -> Result<()> {
        let text = r#"[
            12345678901234567890123456789012345678901234567890,
            -0.12345678901234567890123456789012345678900, 1E99999, -0,
            {"$serde_json::private::Number":"42"},
            {"\u0024serde_json::private::Number":1.25,"name":true},
            {"$serde_json::private::RawValue":"[1]"}
        ]"#;
        let document = text.parse::<JsonDocument>()?;
        let values = document.as_value();
        assert_eq!(
            values[0].to_string(),
            "12345678901234567890123456789012345678901234567890"
        );
        assert_eq!(
            values[1].to_string(),
            "-0.12345678901234567890123456789012345678900"
        );
        assert_eq!(values[2].to_string(), "1e+99999");
        assert_eq!(values[3].to_string(), "-0");
        assert_eq!(values[4]["$serde_json::private::Number"], "42");
        assert!(values[5]["$serde_json::private::Number"].is_number());
        assert_eq!(values[5]["name"], true);
        assert_eq!(values[6]["$serde_json::private::RawValue"], "[1]");
        assert_eq!(document.to_string().parse::<JsonDocument>()?, document);
        assert_eq!(JsonDocument::from_value(values.clone())?, document);
        Ok(())
    }

    #[test]
    fn invalid_input_never_becomes_a_partial_document() {
        for text in [
            r#"{"a":null,"\u0061":1}"#,
            r#"[{"info":[{"😀":false,"\ud83d\ude00":true}]}]"#,
            r#"{"$serde_json::private::Number":"1","\u0024serde_json::private::Number":"2"}"#,
            r#"{"x":[0,]}"#,
            r#"{"x":1 "y":2}"#,
            r#"{"x":1,}"#,
            r#"{"x" 1}"#,
            r#"{false:true}"#,
            r#""\ud800""#,
            r#"[1e]"#,
            r#"[01]"#,
            "[null true]",
            "{} {}",
            "\u{000c}true",
            " ",
        ] {
            assert!(text.parse::<JsonDocument>().is_err(), "{text}");
        }
        assert!(JsonDocument::from_slice(b"\"\xff\"").is_err());
    }

    #[test]
    fn documents_cannot_acquire_text_index_semantics() -> Result<()> {
        use crate::data::{Key, Migrations, Model};
        #[derive(Model)]
        #[model(name = "docs.Note", table = "docs_note", index(body))]
        struct Note {
            id: Key<Self>,
            body: JsonDocument,
        }
        let dir = tempfile::tempdir()?;
        let migrations = Migrations::new(dir.path()).model::<Note>();
        assert!(
            matches!(migrations.make(),Err(Error::Schema(reason)) if reason.contains("docs_note.body"))
        );
        Ok(())
    }

    #[test]
    fn depth_limit_matches_for_text_and_existing_values() -> Result<()> {
        let nested = format!("{}null{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
        let value = nested.parse::<JsonDocument>()?.into_value();
        assert!(JsonDocument::from_value(value.clone()).is_ok());
        assert!(JsonDocument::from_value(Value::Array(vec![value])).is_err());
        assert!(format!("[{nested}]").parse::<JsonDocument>().is_err());
        let mut doc: JsonDocument = "[true]".parse()?;
        let deep = JsonPatch::Set(nested.parse()?);
        assert!(doc.patch(&JsonPath::new().index(0), deep).is_err());
        assert_eq!(doc.as_value(), &json!([true]));
        Ok(())
    }
}
