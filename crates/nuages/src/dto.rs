//! Request and response schemas for custom JSON routes (feature `dto`).
//!
//! Pass `dto::request::<Input>` and `dto::response::<Output>` to the route.
//! Use `#[serde(deny_unknown_fields)]` on closed request objects. The same
//! schema is used for validation and OpenAPI. Deserialization and application
//! rules still check values such as calendar dates and integer overflow.

use crate::{
    Date, Decimal, LocalTime, ObjectId, UtcDateTime, UuidKey, UuidRef,
    data::{Key, Kind, Revision},
    spec,
};
use schemars::{JsonSchema, Schema, SchemaGenerator, generate::SchemaSettings};
use serde_json::{Value, json};
use std::borrow::Cow;

/// Generate a schema for the JSON accepted by `T`, including input defaults.
pub fn request<T: JsonSchema + ?Sized>() -> Value {
    schema::<T>(SchemaSettings::draft2020_12().for_deserialize())
}

/// Generate a schema for the JSON emitted by `T`, including output-only fields.
pub fn response<T: JsonSchema + ?Sized>() -> Value {
    schema::<T>(SchemaSettings::draft2020_12().for_serialize())
}

fn schema<T: JsonSchema + ?Sized>(mut settings: SchemaSettings) -> Value {
    settings.inline_subschemas = true;
    settings.meta_schema = None;
    settings
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

/// A schema marker for a positive base-10 integer carried as a string.
/// Use `#[schemars(with = "nuages::dto::PositiveInteger")]` on a string field.
/// The marker imposes no application-specific upper bound.
pub enum PositiveInteger {}

/// A canonical positive decimal string that must fit a signed 64-bit column.
/// Keep [PositiveInteger] for counts with no such storage bound.
pub enum PositiveI64 {}

/// A schema marker for zero or a positive base-10 integer carried as a string.
/// Use `#[schemars(with = "nuages::dto::NonNegativeInteger")]` on a string field.
pub enum NonNegativeInteger {}

// Sharing the schema name across all models is intentional. A reference
// carries only a key and never imports the model's fields into a DTO.
macro_rules! scalar {
    ($ty:ident $(<$model:ident>)? => $schema:expr) => {
        impl $(<$model>)? JsonSchema for $ty $(<$model>)? {
            fn inline_schema() -> bool { true }
            fn schema_name() -> Cow<'static, str> {
                concat!("Nuages", stringify!($ty)).into()
            }
            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                Schema::try_from($schema).expect("Nuages scalar schemas are objects")
            }
        }
    };
}

// JSON Schema's maximum only applies to numbers, but the wire value is a
// decimal string. The key schema already excludes longer strings. At equal
// length the first differing digit determines whether the value is too large.
fn positive_i64() -> Value {
    static OVERFLOW: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        let limit = i64::MAX.to_string();
        // For each position accept a larger digit or the same digit
        // followed by an overflowing suffix. Shorter numbers always fit.
        let mut prefix = String::new();
        for digit in limit.bytes().rev() {
            if !prefix.is_empty() {
                prefix.insert(0, char::from(digit));
            }
            if digit < b'9' {
                let greater = format!("[{}-9]", char::from(digit + 1));
                prefix = if prefix.is_empty() {
                    greater
                } else {
                    format!("(?:{greater}|{prefix})")
                };
            }
        }
        json!({"type":"string","minLength":limit.len(),"pattern":format!("^{prefix}")})
    });
    let mut schema = spec::scalar_type(Kind::Key, false);
    schema["not"] = OVERFLOW.clone();
    schema
}

scalar!(Key<M> => positive_i64());
scalar!(UuidKey<M> => spec::scalar_type(Kind::UuidKey, false));
scalar!(UuidRef<M> => spec::scalar_type(Kind::UuidRef, false));
scalar!(ObjectId => json!({"oneOf": [positive_i64(), spec::scalar_type(Kind::UuidKey, false)]}));
scalar!(Revision => spec::scalar_type(Kind::Revision, false));
scalar!(Date => spec::scalar_type(Kind::Date, false));
scalar!(LocalTime => spec::scalar_type(Kind::LocalTime, false));
scalar!(UtcDateTime => spec::scalar_type(Kind::UtcDateTime, false));
scalar!(PositiveInteger => spec::positive_integer());
scalar!(PositiveI64 => positive_i64());
scalar!(NonNegativeInteger => json!({"type":"string","pattern":"^(0|[1-9][0-9]*)$"}));

impl<const P: u8, const S: u8> JsonSchema for Decimal<P, S> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        format!("NuagesDecimal{P}Scale{S}").into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        // The parser allows a shorter fraction. The serializer emits the
        // declared number of fractional digits, including trailing zeroes.
        let kind = Kind::Decimal {
            precision: P,
            scale: S,
        };
        if kind.encoded_range().is_err() {
            return false.into();
        }
        Schema::try_from(spec::scalar_type(kind, generator.contract().is_serialize()))
            .expect("Nuages decimal schemas are objects")
    }
}
