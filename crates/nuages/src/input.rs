//! A single strict parser for forms, query strings and scalar JSON objects.
use crate::{Error, Result};
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

pub(crate) type Fields = Map<String, Value>;

/// Detect duplicate field names at every nesting depth during deserialization.
/// Reading into serde_json::Value first would already have erased duplicates.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(Checked)
    }
}

struct Checked;

impl<'de> Visitor<'de> for Checked {
    type Value = Unique;
    fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.write_str("JSON with unique object keys")
    }
    fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
        Ok(Unique(Value::Null))
    }
    fn visit_str<E>(self, s: &str) -> std::result::Result<Unique, E> {
        Ok(Unique(s.into()))
    }
    fn visit_string<E>(self, s: String) -> std::result::Result<Unique, E> {
        Ok(Unique(s.into()))
    }
    fn visit_bool<E>(self, b: bool) -> std::result::Result<Unique, E> {
        Ok(Unique(b.into()))
    }
    fn visit_i64<E>(self, i: i64) -> std::result::Result<Unique, E> {
        Ok(Unique(i.into()))
    }
    fn visit_u64<E>(self, u: u64) -> std::result::Result<Unique, E> {
        Ok(Unique(u.into()))
    }
    fn visit_f64<E>(self, v: f64) -> std::result::Result<Unique, E> {
        Ok(Unique(v.into()))
    }
    fn visit_seq<A: de::SeqAccess<'de>>(
        self,
        mut values: A,
    ) -> std::result::Result<Unique, A::Error> {
        let mut array = Vec::new();
        while let Some(Unique(value)) = values.next_element()? {
            array.push(value)
        }
        Ok(Unique(Value::Array(array)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut input: A) -> std::result::Result<Unique, A::Error> {
        let mut fields = Fields::new();
        while let Some(key) = input.next_key::<String>()? {
            if fields.contains_key(&key) {
                return Err(de::Error::custom("duplicate field"));
            }
            fields.insert(key, input.next_value::<Unique>()?.0);
        }
        Ok(Unique(Value::Object(fields)))
    }
}

pub(crate) fn json(bytes: &[u8]) -> Result<Fields> {
    match serde_json::from_slice::<Unique>(bytes) {
        Ok(Unique(Value::Object(fields))) => Ok(fields),
        _ => Err(Error::Invalid("expected a JSON object with unique keys")),
    }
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
    fn duplicate_or_malformed_form_fields() {
        for bytes in ["bad=%", "bad=%ZZ", "bad=%ff", "x=1&%78=2", "a=1&a", "=x"] {
            assert!(encoded(bytes.as_bytes(), None).is_err());
        }
        let fields = encoded(b"q=a+b%252f&selected=1&selected=2", Some("selected")).unwrap();
        assert_eq!(fields["q"], "a b%2f");
        assert_eq!(fields["selected"], serde_json::json!(["1", "2"]));
    }
}
