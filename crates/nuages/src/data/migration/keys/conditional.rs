//! A partial key is a unique index, never a table UNIQUE constraint.
//! Keep its predicate in the snapshot, operation delta and generated name.
use super::super::{
    CheckExpr, CheckOp, CheckValue, Table,
    schema::{column_list, ident},
};
use super::Key;
use crate::{Error, Result, data::Kind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::data::migration) struct ConditionalKey {
    pub columns: Vec<String>,
    pub predicate: CheckExpr,
}

fn name(table: &Table, columns: &[String], condition: &CheckExpr) -> String {
    table.key_name("uqif", &[columns.join(","), condition.sql()])
}

impl ConditionalKey {
    pub(in crate::data::migration) fn name(&self, table: &Table) -> String {
        name(table, &self.columns, &self.predicate)
    }

    pub(in crate::data::migration) fn create(
        &self,
        table: &Table,
        dialect: crate::db::Dialect,
    ) -> (String, String) {
        let index = self.name(table);
        let sql = format!(
            "CREATE UNIQUE INDEX {} ON {} ({}) WHERE {}",
            ident(&index),
            ident(&table.name),
            column_list(&self.columns),
            self.predicate.sql_for(table, dialect)
        );
        (index, sql)
    }

    pub(in crate::data::migration) fn uses(&self, column: &str) -> bool {
        self.columns.iter().any(|c| c == column) || self.predicate.uses(column)
    }
}

impl Table {
    pub(in crate::data::migration) fn conditional_uses(&self, column: &str) -> bool {
        self.conditional_unique.iter().any(|key| key.uses(column))
    }

    pub(in crate::data::migration) fn validate_conditional(&self) -> Result<()> {
        let invalid = || {
            Error::Schema(format!(
                "invalid or duplicate conditional unique key on {}",
                self.name
            ))
        };
        if self
            .conditional_unique
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
        {
            return Err(invalid());
        }
        for key in &self.conditional_unique {
            if key.columns.is_empty() {
                return Err(invalid());
            }
            let mut seen = BTreeSet::new();
            for column in &key.columns {
                if !seen.insert(column)
                    || matches!(self.column(column)?.kind, Kind::Document | Kind::Binary)
                {
                    return Err(invalid());
                }
            }
            // Replay validates the grammar independently of the derive.
            if !matches!(
                &key.predicate,
                CheckExpr::Null { .. }
                    | CheckExpr::Compare {
                        relation: CheckOp::Eq,
                        right: CheckValue::Bool(_),
                        ..
                    }
            ) {
                return Err(invalid());
            }
            key.predicate.validate(self)?;
        }
        Ok(())
    }
}

impl Key {
    pub(in crate::data::migration) fn name(&self, table: &Table) -> String {
        match &self.predicate {
            Some(rule) => name(table, &self.columns, rule),
            None => table.key_name(if self.unique { "uq" } else { "ix" }, &self.columns),
        }
    }

    pub(in crate::data::migration) fn table_unique(&self) -> bool {
        self.unique && self.predicate.is_none()
    }
}
