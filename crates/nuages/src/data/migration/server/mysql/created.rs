//! A DDL marker identifies a CREATE or ADD. The replay digest deliberately
//! removes its newly created facts, so check the declared column details
//! before accepting that digest and advancing the journal.
use super::{BTreeMap, Catalog, Column, Fact, Step, Target, model_checks};

#[derive(Default)]
pub(in super::super) struct Created(BTreeMap<String, BTreeMap<String, Rule>>);

struct Rule {
    comment: Option<String>,
    generated: Option<String>,
    nullable: bool,
}

impl Created {
    pub(in super::super) fn record(&mut self, table: &str, column: &Column) {
        if column.db_comment.is_some() || column.generated.is_some() {
            self.0.entry(table.into()).or_default().insert(
                column.name.clone(),
                Rule {
                    comment: column.db_comment.clone(),
                    generated: column.generated.as_ref().map(|expr| expr.sql()),
                    nullable: column.nullable,
                },
            );
        }
    }

    pub(super) fn matches(&self, step: &Step, catalog: &Catalog) -> bool {
        let Some(rules) = self.0.get(&step.table) else {
            return true;
        };
        let target = match &step.target {
            Target::Table(_) => None,
            Target::Column(name) if rules.contains_key(name) => Some(name),
            _ => return true,
        };
        let mut found = 0;
        for fact in &catalog.0 {
            if fact.kind == "column"
                && fact.table == step.table
                && target.is_none_or(|name| *name == fact.name)
                && let Some(rule) = rules.get(&fact.name)
            {
                if !rule.matches(fact) {
                    return false;
                }
                found += 1;
            }
        }
        found == target.map_or(rules.len(), |_| 1)
    }
}

impl Rule {
    fn matches(&self, fact: &Fact) -> bool {
        if self
            .comment
            .as_ref()
            .is_some_and(|text| text != &fact.stamp)
        {
            return false;
        }
        let Some(expected) = &self.generated else {
            return true;
        };
        // The generated subset consists of stored signed integers with
        // one binary operation. Match the physical (possibly aliased)
        // identifiers, both operands, operator and nullability.
        let Ok([ty, nullable, _, default, collation, extra, expression]) =
            serde_json::from_str::<[serde_json::Value; 7]>(&fact.detail)
        else {
            return false;
        };
        ty == "bigint"
            && nullable == (if self.nullable { "YES" } else { "NO" })
            && default.is_null()
            && collation.is_null()
            && extra == "STORED GENERATED"
            && expression
                .as_str()
                .and_then(model_checks::normalized)
                .as_ref()
                == Some(expected)
    }
}
