//! Request and response schemas for custom JSON routes (feature `dto`).
//!
//! [crate::Route::get_typed] and [crate::Route::post_typed] infer the
//! schemas from your handler. For a custom response or a form, supply
//! [request] or [response] directly to the ordinary route constructors.
//! Use `#[serde(deny_unknown_fields)]` on closed request objects. The same
//! schema is used for validation and OpenAPI. Deserialization and application
//! rules still check values such as calendar dates and integer overflow.

use crate::data::Ref;
use crate::{
    Date, Decimal, LocalTime, ObjectId, UtcDateTime, UuidKey, UuidRef,
    data::{
        Binary, Email, FilePath, Key, Kind, OneTarget, OneToOne, Page, PgArray, PgElement,
        PgEndpoint, PgRange, Revision, Slug, Store, TimeDelta, UnicodeSlug, Url, Uuid, WideDecimal,
    },
    spec,
};
use schemars::{JsonSchema, Schema, SchemaGenerator, generate::SchemaSettings};
use serde_json::{Value, json};
use std::borrow::Cow;

mod count;
pub use count::{Count, PositiveCount};
mod routes;
pub use routes::{Acceptance, Creation};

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

// Keep the resource list envelope. Derive the items with the caller's
// generator so nested references and Serde's input/output names still work.
impl<T: JsonSchema> JsonSchema for Page<T> {
    fn schema_name() -> Cow<'static, str> {
        format!("NuagesPage_{}", T::schema_name()).into()
    }

    fn schema_id() -> Cow<'static, str> {
        format!("nuages::data::Page<{}>", T::schema_id()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let item = generator.subschema_for::<T>().to_value();
        Schema::try_from(spec::page_of(item)).expect("A page schema is an object")
    }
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

scalar!(Key<M> => spec::scalar_type(Kind::Key, false));
scalar!(Ref<M> => spec::scalar_type(Kind::Ref, false));
scalar!(UuidKey<M> => spec::scalar_type(Kind::UuidKey, false));
scalar!(UuidRef<M> => spec::scalar_type(Kind::UuidRef, false));
scalar!(ObjectId => json!({"oneOf": [spec::scalar_type(Kind::Key, false), spec::scalar_type(Kind::UuidKey, false)]}));
scalar!(Revision => spec::scalar_type(Kind::Revision, false));
scalar!(Date => spec::scalar_type(Kind::Date, false));
scalar!(LocalTime => spec::scalar_type(Kind::LocalTime, false));
scalar!(UtcDateTime => spec::scalar_type(Kind::UtcDateTime, false));
scalar!(PositiveInteger => spec::positive_integer());
scalar!(PositiveI64 => spec::scalar_type(Kind::Key, false));
scalar!(NonNegativeInteger => json!({"type":"string","pattern":"^(0|[1-9][0-9]*)$"}));

fn text_value<T: Store>() -> Value {
    let mut schema =
        json!({"type": "string","minLength": 1, "not":{"type":"string","pattern":r"\u0000"}});
    spec::text_constraints(
        &mut schema,
        T::TEXT_RULE.and_then(|rule| rule.format),
        true,
        false,
    );
    schema
}

scalar!(Email => text_value::<Email>());
scalar!(FilePath => text_value::<FilePath>());
scalar!(Slug => text_value::<Slug>());
scalar!(UnicodeSlug => text_value::<UnicodeSlug>());
scalar!(Url => text_value::<Url>());
scalar!(Uuid => text_value::<Uuid>());
scalar!(Binary => spec::scalar_type(Kind::Binary, false));
scalar!(TimeDelta => spec::scalar_type(Kind::Integer, false));

macro_rules! parameterized {
    ($ty:ident<$model:ident: $bound:ident> => $key:expr) => {
        impl<$model: $bound> JsonSchema for $ty<$model> {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                format!("Nuages{}{:?}", stringify!($ty), $key).into()
            }
            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                Schema::try_from(spec::scalar_type(Self::KIND, false))
                    .expect("Nuages field schemas are objects")
            }
        }
    };
}

parameterized!(OneToOne<M: OneTarget> => Self::KIND);
parameterized!(PgArray<T: PgElement> => T::ARRAY);
parameterized!(PgRange<T: PgEndpoint> => T::RANGE);

macro_rules! decimal {
    ($ty:ident) => {
        impl<const P: u8, const S: u8> JsonSchema for $ty<P, S> {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                format!("Nuages{}{P}Scale{S}", stringify!($ty)).into()
            }

            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                // The parser allows a shorter fraction. The serializer
                // emits the declared number of digits including zeroes.
                if !Self::KIND.valid_decimal() {
                    return false.into();
                }
                Schema::try_from(spec::scalar_type(
                    Self::KIND,
                    generator.contract().is_serialize(),
                ))
                .expect("Nuages decimal schemas are objects")
            }
        }
    };
}
decimal!(Decimal);
decimal!(WideDecimal);
