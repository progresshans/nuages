//! Strict parsing for forms, query strings and JSON object requests.
use crate::{Error, Result, data::JsonDocument};
use serde_json::{Map, Value};

pub(crate) type Fields = Map<String, Value>;

/// Slug routing and stored slug values accept the same bytes.
pub(crate) fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub(crate) fn json(bytes: &[u8]) -> Result<Fields> {
    match JsonDocument::from_slice(bytes).map(JsonDocument::into_value) {
        Ok(Value::Object(fields)) => Ok(fields),
        _ => Err(Error::Invalid("expected a JSON object with unique keys")),
    }
}

// Typed service handlers can deserialize to serde_json::Value anywhere in
// their input type. Its private keys would cause an ordinary object to be
// silently reinterpreted as a number or raw JSON. Document inputs bypass
// that second deserialization entirely.
pub(crate) fn typed<T: serde::de::DeserializeOwned>(
    fields: Fields,
    schema: Option<&Value>,
) -> Result<T> {
    fn reserved(v: &Value) -> bool {
        match v {
            Value::Array(a) => a.iter().any(reserved),
            Value::Object(m) => {
                m.contains_key("$serde_json::private::Number")
                    || m.contains_key("$serde_json::private::RawValue")
                    || m.values().any(reserved)
            }
            _ => false,
        }
    }
    let value = Value::Object(fields);
    if reserved(&value) {
        return Err(Error::field("", "invalid_input"));
    }
    serde_path_to_error::deserialize(value).map_err(|error| {
        // Serde paths may contain arbitrary map keys or enum values. Only
        // expose the prefix we can associate with declared wire fields.
        let mut field = crate::FieldError::new("", "invalid_input");
        let mut shape = schema;
        for part in error.path() {
            use serde_path_to_error::Segment;
            let Some(current) = shape else { break };
            match part {
                Segment::Map { key } => {
                    shape = current.get("properties").and_then(|p| p.get(key));
                    if shape.is_none() {
                        break;
                    }
                    field.path.push(key.clone());
                }
                Segment::Seq { index } => {
                    shape = current.get("items");
                    if shape.is_none() {
                        break;
                    }
                    field.path.push(index.to_string());
                }
                Segment::Enum { .. } | Segment::Unknown => break,
            }
        }
        Error::Validation(vec![field])
    })
}

fn decode(s: &[u8]) -> Result<String> {
    let mut decoded = Vec::with_capacity(s.len());
    let mut chars = s.iter().copied();
    while let Some(c) = chars.next() {
        decoded.push(match c {
            b'+' => b' ',
            b'%' => {
                let mut next = || {
                    chars
                        .next()
                        .and_then(|n| char::from(n).to_digit(16))
                        .ok_or(Error::Invalid("percent encoding"))
                };
                (next()? * 16 + next()?) as u8
            }
            c => c,
        });
    }
    String::from_utf8(decoded).map_err(|_| Error::Invalid("utf8"))
}

/// Only explicitly declared collection inputs accept more than one value.
pub(crate) fn encoded(bytes: &[u8], repeated: Option<&str>) -> Result<Fields> {
    encoded_with(bytes, |name| Some(name) == repeated)
}

pub(crate) fn encoded_with(bytes: &[u8], repeated: impl Fn(&str) -> bool) -> Result<Fields> {
    let pairs = bytes
        .split(|b| *b == b'&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let mut parts = pair.splitn(2, |b| *b == b'=');
            Ok((
                decode(parts.next().unwrap_or_default())?,
                decode(parts.next().unwrap_or_default())?,
            ))
        });
    fields_from(pairs, repeated)
}

/// Use the same duplicate and collection semantics when validating a named
/// link. Its arguments are already decoded, including literal '%' and '+'.
pub(crate) fn fields_from(
    pairs: impl IntoIterator<Item = Result<(String, String)>>,
    repeated: impl Fn(&str) -> bool,
) -> Result<Fields> {
    let mut fields = Fields::new();
    for pair in pairs {
        let (key, raw) = pair?;
        if key.is_empty() || key.contains('\0') {
            return Err(Error::Invalid("field name"));
        }
        let value = Value::String(raw);
        if repeated(&key) {
            fields
                .entry(key)
                .or_insert_with(|| Value::Array(vec![]))
                .as_array_mut()
                .ok_or(Error::Invalid("array"))?
                .push(value);
        } else if fields.insert(key, value).is_some() {
            return Err(Error::Invalid("duplicate field"));
        }
    }
    Ok(fields)
}

pub(crate) fn positive_int(value: &str) -> Result<i64> {
    if value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Invalid("positive integer"));
    }
    value
        .parse()
        .map_err(|_| Error::Invalid("positive integer"))
}

pub(crate) fn page(query: &Fields) -> Result<u32> {
    match query.get("page") {
        Some(Value::String(s)) => {
            u32::try_from(positive_int(s)?).map_err(|_| Error::Invalid("page"))
        }
        Some(_) => Err(Error::Invalid("page")),
        None => Ok(1),
    }
}

pub(crate) fn only(input: &Fields, keys: &[&str]) -> Result<()> {
    if input.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(Error::Invalid("unknown field"));
    }
    Ok(())
}

pub(crate) fn required<'a>(input: &'a Fields, name: &str) -> Result<&'a str> {
    match input.get(name) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s),
        None | Some(Value::String(_)) => Err(Error::field(name, "required")),
        _ => Err(Error::field(name, "invalid_type")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_object_keys_and_types() {
        assert!(json(br#"{"a":null,"\u0061":1}"#).is_err());
        assert!(json(br#"{"records":[{"nested":1,"nested":2}]}"#).is_err());
        assert!(json(br#"{"data":{"first":0,"first":false}}"#).is_err());
        assert!(json(b"null").is_err());
        assert!(json(b"{} {}").is_err());
        let fields = json(br#"{"a":null,"b":false,"c":""}"#).unwrap();
        assert_eq!(fields.get("a"), Some(&Value::Null));
        assert_eq!(fields.get("d"), None);
        assert_eq!(fields["b"], false);
        assert_eq!(fields["c"], "");
    }

    #[test]
    fn json_requests_preserve_precise_numbers_and_literal_keys() -> Result<()> {
        let key = "$serde_json::private::Number";
        let fields = json(
            br#"{
            "$serde_json::private::Number": "12",
            "nested": [{"\u0024serde_json::private::Number": "13"}],
            "price": 0.12345678901234567890123456789
        }"#,
        )?;
        assert_eq!(fields[key], "12");
        assert_eq!(fields["nested"][0][key], "13");
        assert_eq!(
            fields["price"].to_string(),
            "0.12345678901234567890123456789"
        );
        assert!(typed::<Value>(fields, None).is_err());
        let ok = typed::<Value>(
            json(br#"{"number":0.12345678901234567890123456789}"#)?,
            None,
        )?;
        assert_eq!(ok["number"].to_string(), "0.12345678901234567890123456789");
        assert!(json(b"0.12345678901234567890123456789").is_err());
        Ok(())
    }

    #[test]
    fn duplicate_or_malformed_form_fields() {
        for bytes in ["bad=%", "bad=%ZZ", "bad=%ff", "x=1&%78=2", "a=1&a", "=x"] {
            assert!(encoded(bytes.as_bytes(), None).is_err());
        }
        let fields = encoded(b"q=a+b%252f&selected=1&selected=2", Some("selected")).unwrap();
        assert_eq!(fields["q"], "a b%2f");
        assert_eq!(fields["selected"], serde_json::json!(["1", "2"]));
    }
}
