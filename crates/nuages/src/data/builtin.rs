//! Common values keep their scalar spelling across ordinary and scoped queries.
//! Parsing input may normalize it, whereas reading an existing value never does.
use super::{
    Error, Json, Kind, Ordered, Result, Row, Scalar, Store, TextFormat, TextRule, UuidKey,
    paths::OptionalValue,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
pub use std::net::IpAddr;
use std::{fmt, str::FromStr};

macro_rules! wire_text {
    ($value:ty) => {
        impl Serialize for $value {
            fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }
        impl<'de> Deserialize<'de> for $value {
            fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
                String::deserialize(d)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}

macro_rules! stored_text {
    ($ty:ty, $format:ident) => {
        impl OptionalValue for $ty {
            type Optional = Option<Self>;
        }
        impl Store for $ty {
            const KIND: Kind = Kind::Text;
            const TEXT_RULE: Option<TextRule> = Some(rule(TextFormat::$format));
            fn read(row: &Row, column: &str) -> Result<Self> {
                let text = String::read(row, column)?;
                let value = text.parse::<Self>().map_err(|_| Error::Storage)?;
                if value.to_string() != text {
                    return Err(Error::Storage);
                }
                Ok(value)
            }
            fn scalar(self) -> Scalar {
                Scalar::Text(self.to_string())
            }
            fn json(&self) -> Json {
                Json::String(self.to_string())
            }
        }
    };
}

const fn rule(format: TextFormat) -> TextRule {
    TextRule::new(None, false, None, None).with_format(format)
}

macro_rules! label {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);
        impl $name {
            pub fn as_str(&self)->&str { &self.0 }
        }
        impl std::ops::Deref for $name {
            type Target=str;
            fn deref(&self)->&str {self.as_str()}
        }
        impl AsRef<str> for $name {
            fn as_ref(&self)->&str {self.as_str()}
        }
        impl FromStr for $name {
            type Err=Error;
            fn from_str(raw:&str)->Result<Self> {
                rule(TextFormat::$name).prepare(raw.into()).map(Self).map_err(Error::Invalid)
            }
        }
        impl TryFrom<String> for $name {
            type Error=Error;
            fn try_from(raw:String)->Result<Self>{
                rule(TextFormat::$name).prepare(raw).map(Self).map_err(Error::Invalid)
            }
        }
        impl From<$name> for String {
            fn from(value:$name)->String {value.0}
        }
        impl fmt::Display for $name {
            fn fmt(&self, f:&mut fmt::Formatter<'_>)->fmt::Result {f.write_str(self.as_str())}
        }
        impl Ordered for $name {type Bound=Self;}
        stored_text!($name,$name);
        wire_text!($name);
    }
}
label!(
    /// A single bare ASCII mailbox, preserving case.
    Email
);
label!(
    /// Absolute HTTP(S) URL, checked before any syntax repairs.
    Url
);
label!(
    /// ASCII route segment with alphanumerics, hyphens and underscores.
    Slug
);
label!(
    /// Stored slug with Unicode alphanumerics. Route matching is configured separately.
    UnicodeSlug
);
label!(
    /// A relative UTF-8 file name, optionally with slash-separated components.
    /// This value does not open the file or grant access to a storage object.
    FilePath
);
stored_text!(IpAddr, IpAddr);

/// An ordinary UUID value. It carries no model identity or foreign key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Uuid(uuid::Uuid);
impl Uuid {
    pub fn new_v4() -> Result<Self> {
        Ok(Self(UuidKey::<()>::new_v4()?.uuid()))
    }
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(uuid::Uuid::from_bytes(bytes))
    }
    pub fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }
}
impl FromStr for Uuid {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        let parsed = uuid::Uuid::try_parse(s).map_err(|_| Error::Invalid("uuid"))?;
        if parsed.hyphenated().encode_lower(&mut [0; 36]) != s {
            return Err(Error::Invalid("uuid"));
        }
        Ok(Self(parsed))
    }
}
impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl Ordered for Uuid {
    type Bound = Self;
}
wire_text!(Uuid);
stored_text!(Uuid, Uuid);

/// An elapsed time, independent of a calendar. JSON and SQL use exact
/// signed microseconds (decimal strings on the wire, like i64).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeDelta(i64);
impl TimeDelta {
    pub const ZERO: Self = Self(0);
    pub const fn from_micros(micros: i64) -> Self {
        Self(micros)
    }
    pub const fn as_micros(self) -> i64 {
        self.0
    }
    pub fn from_secs(seconds: i64) -> Result<Self> {
        seconds
            .checked_mul(1_000_000)
            .map(Self)
            .ok_or(Error::Invalid("duration"))
    }
    pub fn checked_add(self, other: Self) -> Option<Self> {
        self.0.checked_add(other.0).map(Self)
    }
    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.0.checked_sub(other.0).map(Self)
    }
    /// Parse a signed fixed duration such as -PT0.000001S. Reject
    /// calendar lengths and any loss of sub-microsecond precision.
    pub fn parse_duration(raw: &str) -> Result<Self> {
        let d = raw
            .parse::<jiff::SignedDuration>()
            .map_err(|_| Error::Invalid("duration"))?;
        if d.subsec_nanos() % 1000 != 0 {
            return Err(Error::Invalid("duration"));
        }
        i64::try_from(d.as_micros())
            .map(Self)
            .map_err(|_| Error::Invalid("duration"))
    }
}
impl FromStr for TimeDelta {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        let value = s.parse::<i64>().map_err(|_| Error::Invalid("duration"))?;
        if value.to_string() != s {
            return Err(Error::Invalid("duration"));
        }
        Ok(Self(value))
    }
}
impl fmt::Display for TimeDelta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}
wire_text!(TimeDelta);
impl OptionalValue for TimeDelta {
    type Optional = Option<Self>;
}
impl Ordered for TimeDelta {
    type Bound = Self;
}
impl Store for TimeDelta {
    const KIND: Kind = Kind::Integer;
    fn read(row: &Row, column: &str) -> Result<Self> {
        i64::read(row, column).map(Self)
    }
    fn scalar(self) -> Scalar {
        Scalar::Integer(self.0)
    }
    fn json(&self) -> Json {
        self.0.json()
    }
}
