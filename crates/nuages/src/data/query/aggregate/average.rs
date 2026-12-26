//! Keep the exact numerator and denominator until the caller chooses a scale.
//! SQL AVG(bigint) is a binary float on SQLite and uses driver-specific
//! decimal precision on the servers.
use super::{Kind, Row};
use crate::{Decimal, Error, Result, Rounding};

/// An exact mean of non-NULL values. `sum_units / count` is expressed in
/// units of 10^(-scale). Convert once, with an explicit rounding rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Average {
    sum_units: i128,
    count: i64,
    scale: u8,
}

impl Average {
    pub(super) fn read(row: &Row, alias: &str, kind: Kind) -> Result<Option<Self>> {
        let Some(pair) = row.0.try_get::<Option<String>>(alias)? else {
            return Ok(None);
        };
        let (sum, count) = pair.split_once('/').ok_or(Error::Storage)?;
        let scale = match kind {
            Kind::Integer => 0,
            Kind::Decimal { scale, .. } => scale,
            _ => return Err(Error::Internal),
        };
        Ok(Some(Self {
            sum_units: sum.parse().map_err(|_| Error::Constraint)?,
            count: count
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(Error::Storage)?,
            scale,
        }))
    }

    pub fn sum_units(self) -> i128 {
        self.sum_units
    }

    pub fn count(self) -> i64 {
        self.count
    }

    pub fn scale(self) -> u8 {
        self.scale
    }

    pub fn integer(self, rounding: Rounding) -> Result<i64> {
        self.scaled(0, rounding)
    }

    pub fn decimal<const P: u8, const S: u8>(self, rounding: Rounding) -> Result<Decimal<P, S>> {
        crate::data::decimal::limit(P, S)?;
        Decimal::from_scaled(self.scaled(S, rounding)?).map_err(|_| Error::Constraint)
    }

    fn scaled(self, scale: u8, rounding: Rounding) -> Result<i64> {
        let sum = self.sum_units;
        let count = i128::from(self.count);
        let factor = 10_i128.pow(u32::from(scale.abs_diff(self.scale)));
        let (mut value, remainder, divisor) = if scale >= self.scale {
            // Multiplying a wide server SUM by the target scale first can
            // overflow i128 even when the mean fits. Scale the remainder.
            let whole = (sum / count).checked_mul(factor).ok_or(Error::Constraint)?;
            let fraction = (sum % count) * factor;
            (
                whole
                    .checked_add(fraction / count)
                    .ok_or(Error::Constraint)?,
                fraction % count,
                count,
            )
        } else {
            let divisor = count * factor;
            (sum / divisor, sum % divisor, divisor)
        };
        if remainder != 0 {
            let twice = remainder.abs() * 2;
            let increment = match rounding {
                Rounding::Exact => return Err(Error::Invalid("average rounding required")),
                Rounding::HalfEven => twice > divisor || (twice == divisor && value % 2 != 0),
                Rounding::HalfAwayFromZero => twice >= divisor,
            };
            if increment {
                value += sum.signum();
            }
        }
        i64::try_from(value).map_err(|_| Error::Constraint)
    }
}
