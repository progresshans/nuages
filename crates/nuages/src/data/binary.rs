//! Binary columns are deliberately separate from managed file references.
//! Floating values are finite, with one representation for both signed zeros.
use super::{
    Error, Json, Kind, Ordered, Result, Row, Scalar, Store, ValidatedValue, paths::OptionalValue,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::str::FromStr;

/// A blob in the database, lowercase hexadecimal on the wire.
/// Select it explicitly in the public schema.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct Binary(Vec<u8>);

impl Binary {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}
impl From<Vec<u8>> for Binary {
    fn from(v: Vec<u8>) -> Self {
        Self(v)
    }
}
impl AsRef<[u8]> for Binary {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}
impl FromStr for Binary {
    type Err = Error;
    fn from_str(raw: &str) -> Result<Self> {
        if raw.bytes().any(|ch| ch.is_ascii_uppercase()) {
            return Err(Error::Invalid("binary"));
        }
        hex::decode(raw)
            .map(Self)
            .map_err(|_| Error::Invalid("binary"))
    }
}
impl Serialize for Binary {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(self.as_bytes()))
    }
}
impl<'de> Deserialize<'de> for Binary {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
impl Store for Binary {
    const KIND: Kind = Kind::Binary;
    fn read(row: &Row, column: &str) -> Result<Self> {
        row.0.try_get(column).map(Self).map_err(Into::into)
    }
    fn scalar(self) -> Scalar {
        Scalar::Binary(self.0)
    }
    fn json(&self) -> Json {
        hex::encode(self.as_bytes()).into()
    }
}
impl OptionalValue for Binary {
    type Optional = Option<Self>;
}
impl ValidatedValue for Binary {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        let Scalar::Binary(bytes) = value else {
            return Err("invalid_type");
        };
        Ok(Self(bytes.clone()))
    }
}

impl Store for f64 {
    const KIND: Kind = Kind::Float;
    fn read(row: &Row, column: &str) -> Result<Self> {
        let value: f64 = row.0.try_get(column)?;
        if !value.is_finite() {
            return Err(Error::Storage);
        }
        Ok(if value == 0.0 { 0.0 } else { value })
    }
    fn scalar(self) -> Scalar {
        if !self.is_finite() {
            return Scalar::Rejected("non_finite");
        }
        Scalar::Float(if self == 0.0 { 0 } else { self.to_bits() })
    }
    fn json(&self) -> Json {
        (*self).into()
    }
}
impl Ordered for f64 {
    type Bound = Self;
}
impl OptionalValue for f64 {
    type Optional = Option<Self>;
}
impl ValidatedValue for f64 {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        let Scalar::Float(bits) = value else {
            return Err("invalid_type");
        };
        let v = Self::from_bits(*bits);
        if v.is_finite() {
            Ok(v)
        } else {
            Err("non_finite")
        }
    }
}
