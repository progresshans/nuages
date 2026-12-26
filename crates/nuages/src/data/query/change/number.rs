//! Fixed-point functions operate on the same signed units as storage.
//! Never route a value through floating point, even for rounding ties.
use super::*;
use crate::{Decimal, Rounding};

#[derive(Clone, Copy)]
pub(in crate::data::query) enum Op {
    Abs,
    Decimal(Kind),
    Integer(Rounding),
    Round(u8, Rounding),
    Floor,
    Ceil,
}

impl<M, T: Store> ValueExpr<M, T> {
    fn number<U: Store>(self, op: Op) -> ValueExpr<M, U> {
        ValueExpr::new(Node::Number(self.node.into(), T::KIND, op))
    }
}

macro_rules! numbers {
    ($integer:ty, $decimal:ty) => {
        impl<M: Model> Column<M, $integer> {
            pub fn abs(self) -> ValueExpr<M, $integer> {
                self.expr().abs()
            }
            pub fn as_decimal<const P: u8, const S: u8>(self) -> ValueExpr<M, $decimal> {
                self.expr().as_decimal()
            }
        }
        impl<M: Model, const P: u8, const S: u8> Column<M, $decimal> {
            pub fn abs(self) -> ValueExpr<M, $decimal> {
                self.expr().abs()
            }
            pub fn round(self, places: u8, mode: Rounding) -> ValueExpr<M, $decimal> {
                self.expr().round(places, mode)
            }
            pub fn as_integer(self, mode: Rounding) -> ValueExpr<M, $integer> {
                self.expr().as_integer(mode)
            }
            pub fn floor(self) -> ValueExpr<M, $integer> {
                self.expr().floor()
            }
            pub fn ceil(self) -> ValueExpr<M, $integer> {
                self.expr().ceil()
            }
        }

        impl<M> ValueExpr<M, $integer> {
            /// Signed absolute value. The magnitude of i64::MIN is out of range.
            pub fn abs(self) -> Self {
                self.number(Op::Abs)
            }

            /// Represent the integer at the requested scale, e.g. 7 becomes 7.00.
            /// Values outside the destination precision fail at execution.
            pub fn as_decimal<const P: u8, const S: u8>(self) -> ValueExpr<M, $decimal> {
                self.number(Op::Decimal(<Decimal<P, S> as Store>::KIND))
            }
        }

        impl<M, const P: u8, const S: u8> ValueExpr<M, $decimal> {
            pub fn abs(self) -> Self {
                self.number(Op::Abs)
            }
            /// Keep the declared scale and round to the requested number of
            /// fractional places. More places than the scale leave the value unchanged.
            pub fn round(self, places: u8, mode: Rounding) -> Self {
                self.number(Op::Round(places, mode))
            }
            /// Convert to a whole integer using an explicit rounding policy.
            pub fn as_integer(self, mode: Rounding) -> ValueExpr<M, $integer> {
                self.number(Op::Integer(mode))
            }
            /// Greatest integer less than or equal to this value.
            pub fn floor(self) -> ValueExpr<M, $integer> {
                self.number(Op::Floor)
            }
            /// Least integer greater than or equal to this value.
            pub fn ceil(self) -> ValueExpr<M, $integer> {
                self.number(Op::Ceil)
            }
        }
    };
}
numbers!(i64, Decimal<P, S>);
numbers!(Option<i64>, Option<Decimal<P, S>>);

impl Op {
    /// The generated fragments below contain only integer constants derived
    /// from a validated decimal declaration. Input values are always bound.
    fn formula(self, source: Kind, dialect: Dialect) -> Result<(String, Option<String>)> {
        let scale = match source {
            Kind::Decimal { scale, .. } => {
                // A cast or a nullable literal can name an invalid generic
                // precision without ever constructing a Decimal value.
                source.encoded_range()?;
                scale
            }
            Kind::Integer => 0,
            _ => return Err(Error::Internal),
        };
        let places = match self {
            Self::Abs => return Ok(("ABS(v)".into(), None)),
            Self::Decimal(target) => {
                let Kind::Decimal { scale, .. } = target else {
                    return Err(Error::Internal);
                };
                let (_, max) = target.encoded_range()?;
                let factor = 10_i64.pow(scale.into());
                let limit = max / factor;
                return Ok((
                    format!("v * {factor}"),
                    Some(format!("v NOT BETWEEN -{limit} AND {limit}")),
                ));
            }
            Self::Round(places, _) => places,
            _ => 0,
        };
        if places >= scale {
            return Ok(("v".into(), None));
        }
        // At most 18 digits. The quotient, absolute remainder and even a
        // rounded result just outside the decimal range all fit in i64.
        let unit = 10_i64.pow(u32::from(scale - places));
        let division = if dialect == Dialect::MySql {
            "DIV"
        } else {
            "/"
        };
        let whole = format!("(v {division} {unit})");
        let rem = format!("(v % {unit})");
        let mode = match self {
            Self::Floor => {
                return Ok((
                    format!("{whole} - CASE WHEN {rem} < 0 THEN 1 ELSE 0 END"),
                    None,
                ));
            }
            Self::Ceil => {
                return Ok((
                    format!("{whole} + CASE WHEN {rem} > 0 THEN 1 ELSE 0 END"),
                    None,
                ));
            }
            Self::Round(_, mode) | Self::Integer(mode) => mode,
            _ => return Err(Error::Internal),
        };
        let half = unit / 2;
        let mut invalid = None;
        let result = match mode {
            Rounding::Exact => {
                invalid = Some(format!("{rem} <> 0"));
                whole
            }
            Rounding::HalfAwayFromZero | Rounding::HalfEven => {
                let increment = if mode == Rounding::HalfEven {
                    format!("ABS({rem}) > {half} OR (ABS({rem}) = {half} AND {whole} % 2 <> 0)")
                } else {
                    format!("ABS({rem}) >= {half}")
                };
                format!(
                    "({whole} + CASE WHEN {increment} THEN CASE WHEN v < 0 THEN -1 ELSE 1 END ELSE 0 END)"
                )
            }
        };
        if matches!(self, Self::Integer(_)) {
            return Ok((result, invalid));
        }
        let scaled = format!("({result} * {unit})");
        if invalid.is_none() {
            let (_, max) = source.encoded_range()?;
            invalid = Some(format!("ABS({scaled}) > {max}"));
        }
        Ok((scaled, invalid))
    }

    pub(super) fn render(
        self,
        input: &Node,
        source: Kind,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
    ) -> Result<()> {
        let (result, invalid) = self.formula(source, dialect)?;
        // A named operand prevents copying nested expressions. The inner
        // SELECT may refer to the outer row on all supported engine versions.
        sql.push("(SELECT CAST(");
        if let Some(test) = invalid {
            sql.push("CASE WHEN ").push(test).push(" THEN ");
            render::overflow(sql, dialect, level);
            sql.push(" ELSE ").push(result).push(" END");
        } else {
            sql.push(result);
        }
        sql.push(match dialect {
            Dialect::Sqlite => " AS INTEGER)",
            Dialect::Postgres => " AS BIGINT)",
            Dialect::MySql => " AS SIGNED)",
        });
        sql.push(" FROM (SELECT ");
        input.render(sql, dialect, level, source)?;
        sql.push(" AS v) AS numeric_input)");
        Ok(())
    }
}
