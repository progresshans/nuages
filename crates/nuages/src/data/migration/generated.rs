//! Migration files hold a closed expression and physical source names.
//! Old histories never depend on the current application's Rust identifiers.
use super::schema::{Column, Table, ident};
use crate::{
    Error, Result,
    data::{GeneratedExpression, GeneratedOperand, GeneratedOperator, Kind},
};

impl GeneratedExpression {
    pub(super) fn physical(
        self,
        resolve: impl Fn(&str) -> Result<String>,
    ) -> Result<GeneratedExpression<String>> {
        let map = |value| {
            Ok::<_, Error>(match value {
                GeneratedOperand::Integer(n) => GeneratedOperand::Integer(n),
                GeneratedOperand::Column(name) => GeneratedOperand::Column(resolve(name)?),
            })
        };
        Ok(GeneratedExpression {
            left: map(self.left)?,
            right: map(self.right)?,
            operator: self.operator,
        })
    }
}

impl GeneratedExpression<String> {
    pub(super) fn sql(&self) -> String {
        let operand = |input: &GeneratedOperand<String>| match input {
            GeneratedOperand::Integer(n) => n.to_string(),
            GeneratedOperand::Column(name) => ident(name),
        };
        let op = match self.operator {
            GeneratedOperator::Add => "+",
            GeneratedOperator::Subtract => "-",
            GeneratedOperator::Multiply => "*",
        };
        format!("({} {op} {})", operand(&self.left), operand(&self.right))
    }

    pub(super) fn uses(&self, field: &str) -> bool {
        [&self.left, &self.right]
            .into_iter()
            .any(|v| matches!(v, GeneratedOperand::Column(name) if name == field))
    }
}

impl Column {
    pub(super) fn validate_generated(&self, table: &Table) -> Result<()> {
        let Some(expr) = &self.generated else {
            return Ok(());
        };
        let invalid = || {
            Error::Schema(format!(
                "{}.{} requires stored integer operands, compatible nullability and no default",
                table.name, self.name
            ))
        };
        if self.kind != Kind::Integer || self.default.is_some() || self.literal_default.is_some() {
            return Err(invalid());
        }
        let mut uses_field = false;
        for input in [&expr.left, &expr.right] {
            if let GeneratedOperand::Column(name) = input {
                uses_field = true;
                let source = table.column(name)?;
                if source.kind != Kind::Integer
                    || source.generated.is_some()
                    || (source.nullable && !self.nullable)
                {
                    return Err(invalid());
                }
            }
        }
        if !uses_field {
            return Err(invalid());
        }
        Ok(())
    }
}
