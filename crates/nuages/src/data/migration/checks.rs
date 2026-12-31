//! Persist a typed expression tree. Column names are checked against the
//! table snapshot before use. No fragment of SQL comes from a declaration.
use super::{Change, Table, schema::ident};
use crate::{Error, Result, data::Kind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(test)]
pub(super) mod tests;

// Include the table because MySQL check names share a schema-wide namespace.
// Expression spelling is independent of whitespace in the Rust declaration.
pub(super) fn check_name(table: &str, sql: &str) -> String {
    let hash = Sha256::digest(format!("{table}.{sql}"));
    format!("nuages_ck_{}", hex::encode(&hash[..16]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOp {
    Eq,
    Ne,
    Lt,
    Lte,
    Gt,
    Gte,
}

impl CheckOp {
    // Normalize literals on the left and push NOT down to each comparison.
    // SQL's UNKNOWN remains UNKNOWN under both rewrites.
    pub const fn normalized(self, swap: bool, negate: bool) -> Self {
        let op = match (self, swap) {
            (Self::Lt, true) => Self::Gt,
            (Self::Lte, true) => Self::Gte,
            (Self::Gt, true) => Self::Lt,
            (Self::Gte, true) => Self::Lte,
            _ => self,
        };
        if !negate {
            return op;
        }
        match op {
            Self::Eq => Self::Ne,
            Self::Ne => Self::Eq,
            Self::Lt => Self::Gte,
            Self::Lte => Self::Gt,
            Self::Gt => Self::Lte,
            Self::Gte => Self::Lt,
        }
    }

    /// The derive checks concrete storage kinds, including aliases. Replay
    /// checks the same rule against the two stored column definitions.
    pub const fn allows(self, left: Kind, right: Kind) -> bool {
        match (left, right) {
            (Kind::Integer, Kind::Integer)
            | (Kind::Text, Kind::Text)
            | (Kind::Date, Kind::Date)
            | (Kind::LocalTime, Kind::LocalTime)
            | (Kind::UtcDateTime, Kind::UtcDateTime) => true,
            (Kind::Bool, Kind::Bool) => matches!(self, Self::Eq | Self::Ne),
            (
                Kind::Decimal {
                    precision: a,
                    scale: b,
                },
                Kind::Decimal {
                    precision: c,
                    scale: d,
                },
            )
            | (
                Kind::WideDecimal {
                    precision: a,
                    scale: b,
                },
                Kind::WideDecimal {
                    precision: c,
                    scale: d,
                },
            ) => a == c && b == d,
            _ => false,
        }
    }

    fn sql(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "<>",
            Self::Lt => "<",
            Self::Lte => "<=",
            Self::Gt => ">",
            Self::Gte => ">=",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckValue {
    Column(String),
    Integer(i64),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckExpr {
    Compare {
        column: String,
        relation: CheckOp,
        right: CheckValue,
    },
    Null {
        column: String,
        negated: bool,
    },
    All {
        terms: Vec<Self>,
    },
    Any {
        terms: Vec<Self>,
    },
}

impl CheckExpr {
    pub const fn permits_null_test(kind: Kind, nullable: bool) -> bool {
        nullable && !kind.is_key() && !kind.is_ref() && !matches!(kind, Kind::Revision)
    }

    /// Flatten associative groups. Parentheses still separate AND from OR.
    pub fn combine(all: bool, left: Self, right: Self) -> Self {
        let terms = |item| match (all, item) {
            (true, Self::All { terms }) | (false, Self::Any { terms }) => terms,
            (_, term) => vec![term],
        };
        let mut group = terms(left);
        group.extend(terms(right));
        if all {
            Self::All { terms: group }
        } else {
            Self::Any { terms: group }
        }
    }

    pub(super) fn uses(&self, field: &str) -> bool {
        match self {
            Self::Compare { column, right, .. } => {
                column == field || matches!(right, CheckValue::Column(other) if other == field)
            }
            Self::Null { column, .. } => column == field,
            Self::All { terms } | Self::Any { terms } => terms.iter().any(|term| term.uses(field)),
        }
    }

    pub(super) fn validate(&self, table: &Table) -> Result<()> {
        let invalid = || Error::Schema(format!("invalid model CHECK on {}", table.name));
        let column = |name: &str| {
            if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return Err(invalid());
            }
            table.column(name)
        };
        match self {
            Self::Compare {
                column: name,
                relation,
                right,
            } => {
                let left = column(name)?.kind;
                let right = match right {
                    CheckValue::Column(other) => {
                        if column(name)?.native != column(other)?.native {
                            return Err(Error::Schema(format!(
                                "CHECK on {}.{name} mixes native and encoded columns",
                                table.name
                            )));
                        }
                        column(other)?.kind
                    }
                    CheckValue::Integer(_) => Kind::Integer,
                    CheckValue::Bool(_) => Kind::Bool,
                };
                if !relation.allows(left, right) {
                    return Err(Error::Schema(format!(
                        "incompatible CHECK operands on {}.{name}: {left:?} and {right:?}",
                        table.name
                    )));
                }
            }
            Self::Null { column: name, .. } => {
                let field = column(name)?;
                if !Self::permits_null_test(field.kind, field.nullable) {
                    return Err(Error::Schema(format!(
                        "CHECK needs an optional scalar at {}.{name}",
                        table.name
                    )));
                }
            }
            Self::All { terms } | Self::Any { terms } => {
                if terms.len() < 2 {
                    return Err(invalid());
                }
                for term in terms {
                    if matches!(
                        (self, term),
                        (Self::All { .. }, Self::All { .. }) | (Self::Any { .. }, Self::Any { .. })
                    ) {
                        return Err(invalid());
                    }
                    term.validate(table)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn sql(&self) -> String {
        self.render(None)
    }

    pub(super) fn sql_for(&self, table: &Table, dialect: crate::db::Dialect) -> String {
        self.render((dialect == crate::db::Dialect::Postgres).then_some(table))
    }

    fn render(&self, postgres: Option<&Table>) -> String {
        match self {
            Self::Compare {
                column,
                relation,
                right,
            } => {
                let right = match right {
                    CheckValue::Column(other) => ident(other),
                    CheckValue::Integer(n) => n.to_string(),
                    CheckValue::Bool(value)
                        if postgres
                            .is_some_and(|table| table.column(column).is_ok_and(|f| f.native)) =>
                    {
                        value.to_string()
                    }
                    CheckValue::Bool(value) => i64::from(*value).to_string(),
                };
                format!("({} {} {right})", ident(column), relation.sql())
            }
            Self::Null { column, negated } => {
                let not = if *negated { "not " } else { "" };
                format!("({} is {not}null)", ident(column))
            }
            Self::All { terms } | Self::Any { terms } => {
                let op = if matches!(self, Self::All { .. }) {
                    " and "
                } else {
                    " or "
                };
                format!(
                    "({})",
                    terms
                        .iter()
                        .map(|t| t.render(postgres))
                        .collect::<Vec<_>>()
                        .join(op)
                )
            }
        }
    }

    pub(super) fn name(&self, table: &Table) -> String {
        check_name(&table.name, &self.sql())
    }

    pub(super) fn declaration(&self, table: &Table, dialect: crate::db::Dialect) -> String {
        format!(
            "CONSTRAINT {} CHECK {}",
            ident(&self.name(table)),
            self.sql_for(table, dialect)
        )
    }
}

impl Table {
    pub(super) fn validate_checks(&self) -> Result<()> {
        if self.checks.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(Error::Schema(format!(
                "duplicate or unordered CHECK on {}",
                self.name
            )));
        }
        for check in &self.checks {
            check.validate(self)?;
        }
        Ok(())
    }

    pub(super) fn check_sql(&self) -> impl Iterator<Item = String> + '_ {
        self.checks
            .iter()
            .map(|expr| expr.declaration(self, crate::db::Dialect::Sqlite))
    }

    pub(super) fn check_change(&self, model: &str, before: &Self) -> Change {
        let difference = |current: &Self, other: &Self| {
            current
                .checks
                .iter()
                .filter(|expr| !other.checks.contains(expr))
                .cloned()
                .collect()
        };
        Change::AlterChecks {
            model: model.into(),
            add: difference(self, before),
            remove: difference(before, self),
        }
    }
}
