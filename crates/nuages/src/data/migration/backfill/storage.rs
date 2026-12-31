//! A storage transition is a copy between exact representations of one
//! logical value. Changing a unit or choosing a rounding rule is separate.
use super::{Calculation, Dialect, Error, Kind, Result, ident, upgrade};
use crate::data::{migration::schema::Column, native};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Operation {
    Copy(Kind),
    Arithmetic(Calculation),
    Storage { kind: Kind, to_native: bool },
}

#[derive(serde::Serialize)]
pub(super) struct Expressions {
    pub assignment: String,
    pub different: String,
    pub invalid: Option<String>,
}

impl Operation {
    pub fn storage(from: &Column, to: &Column) -> Result<Self> {
        if from.nullable
            || !to.nullable
            || from.kind != to.kind
            || from.native == to.native
            || !matches!(
                from.kind,
                Kind::Bool
                    | Kind::Date
                    | Kind::LocalTime
                    | Kind::UtcDateTime
                    | Kind::Decimal { .. }
                    | Kind::WideDecimal { .. }
            )
        {
            return Err(Error::Schema(format!(
                "storage copy from {} to {} needs a required source and nullable destination of the same bool, date, time, UTC or decimal type (including precision and scale), with one native column",
                from.name, to.name
            )));
        }
        Ok(Self::Storage {
            kind: to.kind,
            to_native: to.native,
        })
    }

    pub fn sql(self, driver: Dialect, from: &str, to: &str) -> Result<Expressions> {
        let target = ident(to);
        let (assignment, invalid) = match self {
            Self::Copy(kind) => (upgrade::copy_expression(driver, from, kind), None),
            Self::Arithmetic(calculation) => {
                let (value, invalid) = calculation.sql(driver, from);
                (value, Some(invalid))
            }
            Self::Storage { kind, to_native } => {
                let source = ident(from);
                let (source_units, target_units) = if to_native {
                    (source, native::read(driver, kind, &target))
                } else {
                    (native::read(driver, kind, &source), target.clone())
                };
                let invalid = native::minimum(driver, kind).map(|minimum| {
                    format!("({source_units} IS NULL OR {source_units} < {minimum})")
                });
                let assignment = if to_native {
                    native::store_column(driver, kind, &source_units)?
                } else {
                    source_units.clone()
                };
                // Reconcile in portable units (including a wide decimal's
                // exact ordinal). NULL targets stay pending.
                let different = format!(
                    "({target} IS NOT NULL AND ({target_units} IS NULL OR {target_units}<>{source_units}))"
                );
                return Ok(Expressions {
                    assignment,
                    different,
                    invalid,
                });
            }
        };
        Ok(Expressions {
            different: format!("{target}<>{assignment}"),
            assignment,
            invalid,
        })
    }
}
