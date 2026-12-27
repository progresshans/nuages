//! Counts travel as canonical decimal strings, preserving digits even when
//! the client cannot represent large integers as JSON numbers.
use super::{NonNegativeInteger, PositiveInteger};
use crate::{Error, Result};
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, fmt, str::FromStr};

/// A nonnegative count or amount in whole units. Zero is represented by `"0"`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Count(String);

/// A strictly positive count such as a rank or the size of a nonempty group.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PositiveCount(String);

macro_rules! count {
    ($ty:ident, $schema:ident, $zero:literal) => {
        impl $ty {
            /// Check a database count or quantity before returning a response.
            /// For wider input, parse a decimal string without a machine limit.
            pub fn new(value: impl Into<i128>) -> Result<Self> {
                let value = value.into();
                if value < 0 || (value == 0 && !$zero) {
                    return Err(Error::Invalid("count"));
                }
                Ok(Self(value.to_string()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $ty {
            type Error = Error;

            fn try_from(value: String) -> Result<Self> {
                let positive = !value.is_empty()
                    && !value.starts_with('0')
                    && value.bytes().all(|c| c.is_ascii_digit());
                if positive || ($zero && value == "0") {
                    Ok(Self(value))
                } else {
                    Err(Error::Invalid("count"))
                }
            }
        }

        impl FromStr for $ty {
            type Err = Error;
            fn from_str(value: &str) -> Result<Self> {
                Self::try_from(value.to_owned())
            }
        }

        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        // The existing marker remains available on user-owned String fields.
        impl JsonSchema for $ty {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                $schema::schema_name()
            }
            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                $schema::json_schema(generator)
            }
        }
    };
}

count!(Count, NonNegativeInteger, true);
count!(PositiveCount, PositiveInteger, false);
