//! Each engine checks the full result before assigning it to a signed i64.
//! The same expressions are used in the range scan and the final snapshot.
use super::{Dialect, ident};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Operator {
    Sum,
    Product,
}

impl Operator {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Sum => "+",
            Self::Product => "*",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Calculation {
    pub operator: Operator,
    pub right: &'static str,
    pub minimum: i64,
}

impl Calculation {
    pub fn sql(self, dialect: Dialect, left: &str) -> (String, String) {
        let operator = self.operator.symbol();
        let operand = |name: &str| {
            let name = ident(name);
            match dialect {
                Dialect::Sqlite => name,
                // Exact, zero-scale operands leave room for the full
                // product (38 decimal digits) without BIGINT overflow.
                Dialect::Postgres | Dialect::MySql => format!("CAST({name} AS DECIMAL(20,0))"),
            }
        };
        let value = format!("({} {operator} {})", operand(left), operand(self.right));
        let minimum = self.minimum;
        let maximum = i64::MAX;
        let invalid = match dialect {
            // Even MIN - 1 can round back to MIN as a REAL. Checking only
            // the numeric bounds after this promotion would allow loss.
            Dialect::Sqlite => format!("typeof({value}) <> 'integer' OR {value} < {minimum}"),
            Dialect::Postgres | Dialect::MySql => format!(
                "{value} NOT BETWEEN CAST('{minimum}' AS DECIMAL(20,0)) AND CAST('{maximum}' AS DECIMAL(20,0))"
            ),
        };
        (value, invalid)
    }
}
