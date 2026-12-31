use std::{
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    str::FromStr,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{Entity, Json, Kind};
use crate::error::{Error, Result};

/// A positive database identifier. In particular, a key is copyable even if
/// its model owns strings. JSON always uses a decimal string.
///
/// ```compile_fail
/// use nuages::data::Key;
/// struct Tag;
/// struct Article;
/// fn lookup(_: Key<Tag>) {}
/// lookup(Key::<Article>::new(1).unwrap());
/// ```
pub struct Key<M>(i64, PhantomData<fn() -> M>);

impl<M> Key<M> {
    pub(crate) const fn typed<T>(self) -> Key<T> {
        Key(self.0, PhantomData)
    }
    pub fn new(value: i64) -> Result<Self> {
        if value > 0 {
            Ok(Self(value, PhantomData))
        } else {
            Err(Error::Invalid("id"))
        }
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    pub(super) const fn erase(self) -> Key<()> {
        Key(self.0, PhantomData)
    }
}

impl<M> Copy for Key<M> {}
impl<M> Clone for Key<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M> PartialEq for Key<M> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<M> Eq for Key<M> {}
impl<M> PartialOrd for Key<M> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl<M> Ord for Key<M> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}
impl<M> Hash for Key<M> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state)
    }
}
impl<M> fmt::Display for Key<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl<M> fmt::Debug for Key<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Key({})", self.0)
    }
}
impl<M> FromStr for Key<M> {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Invalid("id"));
        }
        Self::new(s.parse().map_err(|_| Error::Invalid("id"))?)
    }
}
impl<M> Serialize for Key<M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}
impl<'de, M> Deserialize<'de> for Key<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// A reference stores only the key. Serde uses the same decimal string as
/// [Key] without looking up the target or serializing its fields.
pub struct Ref<M>(Key<M>);
impl<M> Ref<M> {
    pub const fn new(id: Key<M>) -> Self {
        Self(id)
    }
    pub const fn id(self) -> Key<M> {
        self.0
    }
}
impl<M> Clone for Ref<M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M> Copy for Ref<M> {}
impl<M> PartialEq for Ref<M> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<M> Eq for Ref<M> {}
impl<M> fmt::Debug for Ref<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ref({})", self.0)
    }
}

impl<M> Serialize for Ref<M> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
impl<'de, M> Deserialize<'de> for Ref<M> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        Key::<M>::deserialize(deserializer).map(Self)
    }
}

/// JSON-safe optimistic concurrency token. The server owns the next revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct Revision(i64);
impl Revision {
    pub const INITIAL: Self = Self(1);
    pub(crate) const MAX: i64 = (1 << 53) - 1;

    pub fn new(value: i64) -> Result<Self> {
        if (1..=Self::MAX).contains(&value) {
            Ok(Self(value))
        } else {
            Err(Error::Invalid("version"))
        }
    }

    pub const fn get(self) -> i64 {
        self.0
    }
}
impl TryFrom<i64> for Revision {
    type Error = Error;

    fn try_from(value: i64) -> Result<Self> {
        Self::new(value)
    }
}
impl From<Revision> for i64 {
    fn from(value: Revision) -> Self {
        value.get()
    }
}
impl fmt::Display for Revision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl FromStr for Revision {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Invalid("version"));
        }
        Self::new(s.parse().map_err(|_| Error::Invalid("version"))?)
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Change<T> {
    #[default]
    Keep,
    Set(T),
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Change<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::Set)
    }
}

pub struct Row(pub(super) crate::db::Row);

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Scalar {
    Null,
    Integer(i64),
    Float(u64),
    Binary(Vec<u8>),
    Text(String),
    Bool(bool),
    // Typed predicates and assignments are infallible builders. Keep the
    // error code, never the invalid input, until validation or binding.
    Rejected(&'static str),
}

/// Resolve types through the compiler so aliases share the underlying codec.
pub trait Store: Sized {
    const KIND: Kind;
    /// A one-to-one reference keeps its uniqueness through aliases and Option.
    #[doc(hidden)]
    const ONE_TO_ONE: bool = false;
    /// For exact integer types whose full domain fits in a JSON number.
    const INTEGER_RANGE: Option<(i64, i64)> = None;
    const TEXT_RULE: Option<super::TextRule> = None;
    const NULLABLE: bool = false;
    const TARGET: Option<&'static str> = None;
    const TARGET_COLUMNS: &'static [&'static str] = &[];
    fn read(row: &Row, column: &str) -> Result<Self>;
    fn scalar(self) -> Scalar;
    fn json(&self) -> Json;
    fn revision(&self) -> Option<Revision> {
        None
    }
}

/// An insertion factory can return either the field itself or a fallible value.
#[doc(hidden)]
pub trait InsertValue<T> {
    fn into_value(self) -> Result<T>;
}
impl<T: Store> InsertValue<T> for T {
    fn into_value(self) -> Result<T> {
        Ok(self)
    }
}
impl<T: Store> InsertValue<T> for Result<T> {
    fn into_value(self) -> Result<T> {
        self
    }
}
#[doc(hidden)]
pub fn __insert_value<T: Store, V: InsertValue<T>>(value: V) -> Result<Scalar> {
    Ok(value.into_value()?.scalar())
}

impl Store for String {
    const KIND: Kind = Kind::Text;
    fn read(row: &Row, column: &str) -> Result<Self> {
        Ok(row.0.try_get(column)?)
    }
    fn scalar(self) -> Scalar {
        Scalar::Text(self)
    }
    fn json(&self) -> Json {
        Json::String(self.clone())
    }
}
// A signed storage value is distinct from an object key or a revision.
// JSON consumers must be able to round-trip the entire i64 range.
impl Store for i64 {
    const KIND: Kind = Kind::Integer;
    fn read(row: &Row, column: &str) -> Result<Self> {
        Ok(row.0.try_get(column)?)
    }
    fn scalar(self) -> Scalar {
        Scalar::Integer(self)
    }
    fn json(&self) -> Json {
        Json::String(self.to_string())
    }
}

// All engines expose these as signed BIGINT (INTEGER on SQLite).
// Bounds become replayable CHECKs; decoding rejects an out-of-range old row.
macro_rules! bounded_integer {
    ($($number:ty),+) => {$(
        impl Store for $number {
            const KIND: Kind = Kind::Integer;
            const INTEGER_RANGE: Option<(i64, i64)> =
                Some((Self::MIN as i64, Self::MAX as i64));
            fn read(row: &Row, column: &str) -> Result<Self> {
                let value: i64 = row.0.try_get(column)?;
                value.try_into().map_err(|_| Error::Storage)
            }
            fn scalar(self) -> Scalar { Scalar::Integer(self.into()) }
            fn json(&self) -> Json { Json::from(*self) }
        }
    )+}
}
bounded_integer!(i16, i32, u16, u32);

// Epoch days or exact microseconds. No driver-specific timezone or float conversion.
macro_rules! calendar_type {
    ($ty:ident) => {
        impl Store for super::$ty {
            const KIND: Kind = Kind::$ty;
            fn read(row: &Row, column: &str) -> Result<Self> {
                Self::from_raw(row.0.try_get(column)?).map_err(|_| Error::Storage)
            }
            fn scalar(self) -> Scalar {
                Scalar::Integer(self.raw())
            }
            fn json(&self) -> Json {
                Json::String(self.to_string())
            }
        }
    };
}
calendar_type!(Date);
calendar_type!(LocalTime);
calendar_type!(UtcDateTime);

impl<const P: u8, const S: u8> Store for super::Decimal<P, S> {
    const KIND: Kind = Kind::Decimal {
        precision: P,
        scale: S,
    };
    fn read(row: &Row, column: &str) -> Result<Self> {
        Self::from_scaled(row.0.try_get(column)?).map_err(|_| Error::Storage)
    }
    fn scalar(self) -> Scalar {
        Scalar::Integer(self.scaled())
    }
    fn json(&self) -> Json {
        Json::String(self.to_string())
    }
}

impl Store for super::JsonDocument {
    const KIND: Kind = Kind::Document;
    fn read(row: &Row, column: &str) -> Result<Self> {
        let raw: String = row.0.try_get(column)?;
        raw.parse().map_err(|_| Error::Storage)
    }
    fn scalar(self) -> Scalar {
        Scalar::Text(self.to_string())
    }
    fn json(&self) -> Json {
        self.as_value().clone()
    }
}

impl Store for bool {
    const KIND: Kind = Kind::Bool;
    fn read(row: &Row, column: &str) -> Result<Self> {
        Ok(row.0.try_get(column)?)
    }
    fn scalar(self) -> Scalar {
        Scalar::Bool(self)
    }
    fn json(&self) -> Json {
        Json::Bool(*self)
    }
}
impl<M> Store for Key<M> {
    const KIND: Kind = Kind::Key;
    fn read(row: &Row, column: &str) -> Result<Self> {
        Self::new(row.0.try_get(column)?)
    }
    fn scalar(self) -> Scalar {
        Scalar::Integer(self.get())
    }
    fn json(&self) -> Json {
        Json::String(self.to_string())
    }
}
impl<M: Entity> Store for Ref<M> {
    const KIND: Kind = {
        assert!(
            matches!(M::KEY_KIND, Kind::Key),
            "Ref requires an integer primary key"
        );
        Kind::Ref
    };
    const TARGET: Option<&'static str> = Some(M::TABLE);
    const TARGET_COLUMNS: &'static [&'static str] = M::COLUMNS;
    fn read(row: &Row, column: &str) -> Result<Self> {
        Ok(Self(Key::read(row, column)?))
    }
    fn scalar(self) -> Scalar {
        self.id().scalar()
    }
    fn json(&self) -> Json {
        self.id().json()
    }
}
impl Store for Revision {
    const KIND: Kind = Kind::Revision;
    fn revision(&self) -> Option<Revision> {
        Some(*self)
    }
    fn read(row: &Row, column: &str) -> Result<Self> {
        Self::new(row.0.try_get(column)?)
    }
    fn scalar(self) -> Scalar {
        Scalar::Integer(self.get())
    }
    fn json(&self) -> Json {
        self.get().into()
    }
}
impl<T: Store> Store for Option<T> {
    const KIND: Kind = T::KIND;
    const ONE_TO_ONE: bool = T::ONE_TO_ONE;
    const INTEGER_RANGE: Option<(i64, i64)> = T::INTEGER_RANGE;
    const TEXT_RULE: Option<super::TextRule> = T::TEXT_RULE;
    const NULLABLE: bool = {
        assert!(
            !T::NULLABLE,
            "nested Option<T> cannot be represented by one SQL column"
        );
        true
    };
    const TARGET: Option<&'static str> = T::TARGET;
    const TARGET_COLUMNS: &'static [&'static str] = T::TARGET_COLUMNS;
    fn read(row: &Row, column: &str) -> Result<Self> {
        if row.0.is_null(column)? {
            Ok(None)
        } else {
            T::read(row, column).map(Some)
        }
    }
    fn scalar(self) -> Scalar {
        self.map_or(Scalar::Null, Store::scalar)
    }
    fn json(&self) -> Json {
        match self {
            None => Json::Null,
            Some(value) if T::KIND == Kind::Document => super::JsonDocument::wrap(value.json()),
            Some(value) => value.json(),
        }
    }
}
