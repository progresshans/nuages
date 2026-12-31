//! Fixed-scale decimals with a portable, order-preserving representation.
//! An offset and a constant number of digits make lexical and numeric order
//! identical, including across zero. SQLite never coerces the value to REAL.
use super::{
    Error, Json, Kind, Ordered, Result, Row, Scalar, Store, ValidatedValue,
    decimal::{Scaled, parse_units},
    paths::OptionalValue,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, str::FromStr};

/// Exact signed decimal up to 38 total digits. The type parameters are
/// total precision and fractional scale, as in [super::Decimal].
#[derive(Debug, Copy, Clone, Eq, PartialEq, PartialOrd, Ord, Hash)]
pub struct WideDecimal<const P: u8, const S: u8>(i128);

const RANGE: Error = Error::Invalid("decimal out of range");
pub(super) fn offset(p: u8, s: u8) -> Result<i128> {
    if !(1..=38).contains(&p) || s > p {
        return Err(Error::Invalid("invalid wide decimal precision or scale"));
    }
    Ok(10i128.pow(p.into()))
}

pub(super) fn encode(n: i128, p: u8, s: u8) -> Result<String> {
    let base = offset(p, s)? as u128;
    if n.unsigned_abs() >= base {
        return Err(RANGE);
    }
    // The largest valid biased integer exceeds i128::MAX but fits u128.
    let ordinal = base.checked_add_signed(n).ok_or(RANGE)?;
    Ok(format!("{ordinal:0width$}", width = usize::from(p) + 1))
}
pub(super) fn decode(raw: &str, p: u8, s: u8) -> Result<i128> {
    let base = offset(p, s)? as u128;
    if raw.len() != usize::from(p) + 1 || !raw.bytes().all(|c| c.is_ascii_digit()) {
        return Err(Error::Storage);
    }
    let ordinal = raw.parse::<u128>().map_err(|_| Error::Storage)?;
    if ordinal == 0 || ordinal >= 2 * base {
        return Err(Error::Storage);
    }
    Ok(if ordinal >= base {
        (ordinal - base) as i128
    } else {
        -((base - ordinal) as i128)
    })
}
pub(crate) fn parse(raw: &str, p: u8, s: u8) -> Result<i128> {
    parse_units(raw, offset(p, s)? - 1, s)
}

impl<const P: u8, const S: u8> WideDecimal<P, S> {
    pub fn from_scaled(value: i128) -> Result<Self> {
        if value.unsigned_abs() >= offset(P, S)? as u128 {
            return Err(RANGE);
        }
        Ok(Self(value))
    }
    pub const fn scaled(self) -> i128 {
        self.0
    }
    pub fn checked_add(self, other: Self) -> Result<Self> {
        Self::from_scaled(self.0.checked_add(other.0).ok_or(RANGE)?)
    }
    pub fn checked_sub(self, other: Self) -> Result<Self> {
        Self::from_scaled(self.0.checked_sub(other.0).ok_or(RANGE)?)
    }
    pub fn checked_mul_int(self, n: i64) -> Result<Self> {
        Self::from_scaled(self.0.checked_mul(n.into()).ok_or(RANGE)?)
    }
    /// Exact product at the declared scale. Cancel the denominator's
    /// factors before multiplying, so an intermediate overflow never
    /// rejects a representable result.
    pub fn checked_mul(self, other: Self) -> Result<Self> {
        let (mut a, mut b) = (self.0, other.0);
        for divisor in [2, 5] {
            for _ in 0..S {
                if a % divisor == 0 {
                    a /= divisor;
                } else if b % divisor == 0 {
                    b /= divisor;
                } else {
                    return Err(Error::Invalid("decimal rounding required"));
                }
            }
        }
        Self::from_scaled(a.checked_mul(b).ok_or(RANGE)?)
    }
    pub fn checked_sum(values: impl IntoIterator<Item = Self>) -> Result<Self> {
        values
            .into_iter()
            .try_fold(Self::from_scaled(0)?, Self::checked_add)
    }
}
impl<const P: u8, const S: u8> FromStr for WideDecimal<P, S> {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self> {
        parse(value, P, S).map(Self)
    }
}
impl<const P: u8, const S: u8> fmt::Display for WideDecimal<P, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Scaled(self.0, S), f)
    }
}
impl<const P: u8, const S: u8> Serialize for WideDecimal<P, S> {
    fn serialize<T: Serializer>(&self, s: T) -> std::result::Result<T::Ok, T::Error> {
        s.collect_str(self)
    }
}
impl<'de, const P: u8, const S: u8> Deserialize<'de> for WideDecimal<P, S> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
impl<const P: u8, const S: u8> Store for WideDecimal<P, S> {
    const KIND: Kind = Kind::WideDecimal {
        precision: P,
        scale: S,
    };
    fn read(row: &Row, column: &str) -> Result<Self> {
        decode(&String::read(row, column)?, P, S).map(Self)
    }
    fn json(&self) -> Json {
        self.to_string().into()
    }
    fn scalar(self) -> Scalar {
        match encode(self.0, P, S) {
            Ok(s) => Scalar::Text(s),
            Err(_) => Scalar::Rejected("invalid_value"),
        }
    }
}
impl<const P: u8, const S: u8> Ordered for WideDecimal<P, S> {
    type Bound = Self;
}
impl<const P: u8, const S: u8> OptionalValue for WideDecimal<P, S> {
    type Optional = Option<Self>;
}
impl<const P: u8, const S: u8> ValidatedValue for WideDecimal<P, S> {
    fn from_scalar(value: &Scalar) -> std::result::Result<Self, &'static str> {
        let Scalar::Text(raw) = value else {
            return Err("invalid_type");
        };
        decode(raw, P, S).map(Self).map_err(|_| "invalid_value")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    type Price = WideDecimal<38, 10>;
    #[test]
    fn representation_is_monotone_and_exact() -> Result<()> {
        let max = offset(38, 10)? - 1;
        let mut previous = String::new();
        for n in [-max, -1, 0, 1, max] {
            let text = encode(n, 38, 10)?;
            assert_eq!(decode(&text, 38, 10)?, n);
            assert!(text > previous);
            previous = text;
            let value = Price::from_scaled(n)?;
            assert_eq!(value.to_string().parse::<Price>()?, value);
            assert_eq!(value.checked_mul("1".parse()?)?, value);
        }
        assert!(Price::from_scaled(i128::MIN).is_err());
        assert!(
            Price::from_scaled(max)?
                .checked_add(Price::from_scaled(1)?)
                .is_err()
        );
        assert!(
            Price::from_scaled(1)?
                .checked_mul(Price::from_scaled(1)?)
                .is_err()
        );
        for invalid in [
            "-0",
            "1.12345678901",
            "0e1",
            "00",
            "+4",
            "10000000000000000000000000000",
        ] {
            assert!(invalid.parse::<Price>().is_err());
        }
        Ok(())
    }
}
