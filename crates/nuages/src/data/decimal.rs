//! Exact base-ten values shared by all storage engines.
use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Error, Result};

const OUT_OF_RANGE: Error = Error::Invalid("decimal out of range");
const INVALID: Error = Error::Invalid("invalid decimal");

/// A signed fixed-point value with 1 to 18 total digits, including `SCALE`
/// fractional digits. For example, `Decimal<5, 2>` ranges from -999.99 to
/// 999.99. Store the currency separately when representing money.
///
/// Input uses plain decimal strings. Missing fractional digits are padded
/// with zeroes. Extra digits, leading zeroes, a plus sign, negative zero and
/// exponents are rejected. Display and JSON always include the full scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimal<const PRECISION: u8, const SCALE: u8>(i64);

/// How to bring a product back to the declared scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    /// Reject any nonzero remainder.
    Exact,
    /// Round to nearest, choosing the even last retained digit on a tie.
    HalfEven,
    /// Round to nearest, choosing the value farther from zero on a tie.
    HalfAwayFromZero,
}

pub(crate) fn limit(precision: u8, scale: u8) -> Result<i64> {
    if !(1..=18).contains(&precision) || scale > precision {
        return Err(Error::Invalid("invalid decimal precision or scale"));
    }
    Ok(10_i64.pow(u32::from(precision)) - 1)
}

pub(crate) fn parse_scaled(value: &str, precision: u8, scale: u8) -> Result<i64> {
    let max = limit(precision, scale)?;
    parse_units(value, i128::from(max), scale).map(|n| n as i64)
}

// Parse once into signed units. The caller picks an inclusive magnitude
// bound that fits the destination storage width.
pub(super) fn parse_units(value: &str, max: i128, scale: u8) -> Result<i128> {
    let negative = value.starts_with('-');
    let magnitude = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = match magnitude.split_once('.') {
        Some((_, "")) => return Err(INVALID),
        Some(parts) => parts,
        None => (magnitude, ""),
    };
    if whole.is_empty() || (whole.starts_with('0') && whole.len() > 1) {
        return Err(INVALID);
    }
    let padding = usize::from(scale)
        .checked_sub(fraction.len())
        .ok_or(Error::Invalid("decimal scale exceeded"))?;
    let digits = whole
        .bytes()
        .chain(fraction.bytes())
        .chain(std::iter::repeat_n(b'0', padding));
    let mut scaled = 0_i128;
    for digit in digits {
        if !digit.is_ascii_digit() {
            return Err(INVALID);
        }
        scaled = scaled
            .checked_mul(10)
            .and_then(|n| n.checked_add(i128::from(digit - b'0')))
            .ok_or(OUT_OF_RANGE)?;
    }
    if scaled > max {
        return Err(OUT_OF_RANGE);
    }
    if negative && scaled == 0 {
        return Err(INVALID);
    }
    Ok(if negative { -scaled } else { scaled })
}

impl<const P: u8, const S: u8> Decimal<P, S> {
    /// Construct from units of 10^-S. At scale 2, 125 represents 1.25.
    pub fn from_scaled(value: i64) -> Result<Self> {
        let max = limit(P, S)?;
        if !(-max..=max).contains(&value) {
            return Err(OUT_OF_RANGE);
        }
        Ok(Self(value))
    }

    pub const fn scaled(self) -> i64 {
        self.0
    }

    // Every pair of i64 operands fits in i128 even for multiplication.
    // Check both the storage range and the field precision before returning.
    fn from_wide(value: i128) -> Result<Self> {
        Self::from_scaled(i64::try_from(value).map_err(|_| OUT_OF_RANGE)?)
    }

    pub fn checked_add(self, rhs: Self) -> Result<Self> {
        Self::from_wide(i128::from(self.0) + i128::from(rhs.0))
    }

    pub fn checked_sub(self, rhs: Self) -> Result<Self> {
        Self::from_wide(i128::from(self.0) - i128::from(rhs.0))
    }

    /// Accumulate in i128 and check the declared precision on the final sum.
    /// An empty input yields zero.
    pub fn checked_sum(values: impl IntoIterator<Item = Self>) -> Result<Self> {
        let sum = values.into_iter().try_fold(0_i128, |total, value| {
            total.checked_add(i128::from(value.0)).ok_or(OUT_OF_RANGE)
        })?;
        Self::from_wide(sum)
    }

    /// Multiply by an integer quantity without changing the scale.
    pub fn checked_mul_int(self, quantity: i64) -> Result<Self> {
        Self::from_wide(i128::from(self.0) * i128::from(quantity))
    }

    /// Multiply exactly, returning an error if rounding would be necessary.
    pub fn checked_mul(self, rhs: Self) -> Result<Self> {
        self.checked_mul_rounded(rhs, Rounding::Exact)
    }

    /// Multiply before rounding once to the original scale.
    pub fn checked_mul_rounded(self, rhs: Self, rounding: Rounding) -> Result<Self> {
        let product = i128::from(self.0) * i128::from(rhs.0);
        let divisor = 10_i128.pow(u32::from(S));
        let units = product / divisor;
        let remainder = product % divisor;
        if remainder == 0 {
            return Self::from_wide(units);
        }
        let twice = remainder.abs() * 2;
        let increment = match rounding {
            Rounding::Exact => return Err(Error::Invalid("decimal rounding required")),
            Rounding::HalfEven => twice > divisor || (twice == divisor && units % 2 != 0),
            Rounding::HalfAwayFromZero => twice >= divisor,
        };
        Self::from_wide(if increment {
            units + product.signum()
        } else {
            units
        })
    }
}

impl<const P: u8, const S: u8> FromStr for Decimal<P, S> {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        parse_scaled(value, P, S).map(Self)
    }
}

impl<const P: u8, const S: u8> fmt::Display for Decimal<P, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Scaled(self.0, S), f)
    }
}

// Historical snapshots carry the scale at runtime. Render their values with
// the same exact sign handling and trailing zeroes as today's typed models.
pub(super) struct Scaled<T = i64>(pub(super) T, pub(super) u8);

impl<T: Copy + Into<i128>> fmt::Display for Scaled<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let units: i128 = self.0.into();
        let magnitude = units.unsigned_abs();
        let divisor = 10_u128.pow(u32::from(self.1));
        if units < 0 {
            f.write_str("-")?;
        }
        write!(f, "{}", magnitude / divisor)?;
        if self.1 > 0 {
            write!(
                f,
                ".{:0width$}",
                magnitude % divisor,
                width = usize::from(self.1)
            )?;
        }
        Ok(())
    }
}

impl<const P: u8, const S: u8> Serialize for Decimal<P, S> {
    fn serialize<T: Serializer>(&self, serializer: T) -> std::result::Result<T::Ok, T::Error> {
        serializer.collect_str(self)
    }
}

impl<'de, const P: u8, const S: u8> Deserialize<'de> for Decimal<P, S> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Price = Decimal<5, 2>;

    #[test]
    fn invalid_field_is_diagnosed_before_writing_history() -> Result<()> {
        use crate::data::{Key, Migrations, Model};
        #[derive(Model)]
        #[model(name = "bad.Invoice", table = "bad_invoice")]
        struct Invoice {
            id: Key<Self>,
            total: Option<Decimal<19, 2>>,
        }
        let dir = tempfile::tempdir()?;
        let plan = Migrations::new(dir.path()).model::<Invoice>();
        assert!(
            matches!(plan.make(),Err(Error::Schema(reason)) if reason.contains("bad_invoice.total"))
        );
        assert!(dir.path().read_dir()?.next().is_none());
        Ok(())
    }

    #[test]
    fn input_is_exact_and_json_is_always_a_decimal_string() -> Result<()> {
        let price: Price = serde_json::from_str(r#""-0.3""#)?;
        assert_eq!(price.scaled(), -30);
        assert_eq!(serde_json::to_string(&price)?, r#""-0.30""#);
        assert_eq!("7".parse::<Price>()?.to_string(), "7.00");
        assert!(price < Price::from_scaled(0)?);
        assert!(serde_json::from_str::<Price>("1.25").is_err());
        for text in [
            "",
            " 1",
            "+1",
            "00.1",
            "-0",
            "-0.00",
            ".1",
            "1.",
            "1.2.3",
            "1e2",
            "1.200",
            "1000",
            "-1000",
            "9223372036854775808",
        ] {
            assert!(text.parse::<Price>().is_err(), "{text}");
        }
        Ok(())
    }

    #[test]
    fn scale_includes_zero_and_the_full_precision() -> Result<()> {
        let max = 999_999_999_999_999_999;
        let whole = Decimal::<18, 0>::from_scaled(max)?;
        assert_eq!(whole.to_string(), "999999999999999999");
        assert!("1.0".parse::<Decimal<18, 0>>().is_err());
        let fraction: Decimal<18, 18> = "-0.999999999999999999".parse()?;
        assert_eq!(fraction.scaled(), -max);
        assert_eq!(fraction.to_string(), "-0.999999999999999999");
        assert!("1".parse::<Decimal<18, 18>>().is_err());
        assert!(Decimal::<0, 0>::from_scaled(0).is_err());
        assert!(Decimal::<19, 2>::from_scaled(0).is_err());
        assert!("0".parse::<Decimal<2, 3>>().is_err());
        assert!(Price::from_scaled(i64::MIN).is_err());
        Ok(())
    }

    #[test]
    fn totals_and_quantities_check_range_without_narrowing_intermediates() -> Result<()> {
        let price: Price = "0.10".parse()?;
        let line = price.checked_mul_int(3)?;
        assert_eq!(line.to_string(), "0.30");
        assert_eq!(line.checked_sub(price)?.checked_add(price)?, line);
        let max: Price = "999.99".parse()?;
        assert!(max.checked_add(price).is_err());
        assert!(Price::checked_sum([max, max]).is_err());
        assert_eq!(
            Price::checked_sum([max, max, max.checked_mul_int(-1)?])?,
            max
        );
        assert_eq!(Price::checked_sum([])?.scaled(), 0);
        let wide: Decimal<18, 2> = "9999999999999999.99".parse()?;
        assert_eq!(wide.checked_mul("1".parse()?)?, wide);
        assert!(wide.checked_mul_int(i64::MIN).is_err());
        assert!(wide.checked_mul(wide).is_err());
        Ok(())
    }

    #[test]
    fn round_only_when_requested_and_check_the_carry() -> Result<()> {
        use Rounding::{HalfAwayFromZero, HalfEven};

        let half: Price = "0.50".parse()?;
        assert!(half.checked_mul("0.05".parse()?).is_err());
        for (value, factor, even, away) in [
            ("0.05", "0.49", "0.02", "0.02"),
            ("0.05", "0.50", "0.02", "0.03"),
            ("0.05", "0.51", "0.03", "0.03"),
            ("-0.01", "0.50", "0.00", "-0.01"),
            ("-0.07", "0.50", "-0.04", "-0.04"),
        ] {
            let amount = value.parse::<Price>()?;
            let factor = factor.parse()?;
            assert_eq!(
                amount.checked_mul_rounded(factor, HalfEven)?.to_string(),
                even
            );
            assert_eq!(
                amount
                    .checked_mul_rounded(factor, HalfAwayFromZero)?
                    .to_string(),
                away
            );
        }
        let amount: Decimal<3, 2> = "3.03".parse()?;
        // 9.999 rounds to 10.00, which no longer fits three digits.
        assert!(
            amount
                .checked_mul_rounded("3.30".parse()?, HalfEven)
                .is_err()
        );
        Ok(())
    }
}
