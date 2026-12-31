//! Model-level constraint inventory. Do not confuse engine capabilities,
//! the desired model definition and a verified migration chain.
use super::{Migrations, catalog};
use crate::{
    Error, Project, Result,
    data::OnDelete,
    db::{Dialect, Pool},
};
use serde::Serialize;
use std::collections::BTreeMap;

/// Explicit model keys, indexes, foreign keys and named checks. The
/// inventory omits account/module internals and implicit type checks.
/// Only a successful [Project::verified_constraints] sets `verified`.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct ConstraintPlan {
    pub engine: &'static str,
    pub verified: bool,
    /// Whether this engine can express the declared partial unique indexes.
    pub engine_supports_partial_index: bool,
    /// Model support for the restricted unique_if predicate syntax.
    pub model_supports_partial_index: bool,
    pub models: BTreeMap<String, ModelConstraints>,
}

/// Physical names from the current model declaration, including any
/// organization columns used to constrain a scoped relationship.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct ModelConstraints {
    pub table: String,
    pub primary_key: String,
    /// Physical members in key order. A scalar identity has one member.
    pub primary_columns: Vec<String>,
    pub not_null: Vec<String>,
    pub max_lengths: BTreeMap<String, usize>,
    pub minimums: BTreeMap<String, i64>,
    pub unique: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conditional_unique: Vec<ConditionalUnique>,
    pub indexes: Vec<Vec<String>>,
    pub references: Vec<ForeignConstraint>,
    pub checks: Vec<String>,
}

/// A physical unique index and its coverage. A full UNIQUE constraint
/// never satisfies a declaration that permits repeated inactive rows.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct ConditionalUnique {
    pub index: String,
    pub columns: Vec<String>,
    pub predicate: String,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct ForeignConstraint {
    pub columns: Vec<String>,
    pub target: String,
    pub target_columns: Vec<String>,
    pub on_delete: OnDelete,
}

impl Migrations {
    pub(crate) fn constraints(&self, dialect: Dialect) -> Result<ConstraintPlan> {
        let schema = self.schema()?;
        let mut models = BTreeMap::new();
        for (model, table) in &schema.models {
            let mut unique = table.unique.clone();
            let mut references = vec![];
            for field in &table.columns {
                if field.unique {
                    unique.push(vec![field.name.clone()]);
                }
                let Some(target) = field.target.as_ref() else {
                    continue;
                };
                let mut columns = vec![];
                let mut target_columns = vec![];
                if let Some((local, remote)) = schema.scope_pair(table, field)? {
                    columns.push(local.to_owned());
                    target_columns.push(remote.to_owned());
                }
                columns.push(field.name.clone());
                target_columns.push("id".into());
                references.push(ForeignConstraint {
                    columns,
                    target: target.clone(),
                    target_columns,
                    on_delete: field.on_delete.ok_or(Error::Invalid("reference action"))?,
                });
            }
            unique.sort();
            unique.dedup();
            models.insert(
                model.clone(),
                ModelConstraints {
                    table: table.name.clone(),
                    primary_key: if table.primary.is_empty() {
                        "id".into()
                    } else {
                        format!("({})", table.primary.join(", "))
                    },
                    primary_columns: if table.primary.is_empty() {
                        vec!["id".into()]
                    } else {
                        table.primary.clone()
                    },
                    not_null: table
                        .columns
                        .iter()
                        .filter(|f| !f.nullable)
                        .map(|f| f.name.clone())
                        .collect(),
                    max_lengths: table
                        .columns
                        .iter()
                        .filter_map(|f| Some((f.name.clone(), f.max_len?)))
                        .collect(),
                    minimums: table
                        .columns
                        .iter()
                        .filter_map(|f| Some((f.name.clone(), f.min?)))
                        .collect(),
                    unique,
                    conditional_unique: table
                        .conditional_unique
                        .iter()
                        .map(|key| ConditionalUnique {
                            index: key.name(table),
                            columns: key.columns.clone(),
                            predicate: key.predicate.sql_for(table, dialect),
                        })
                        .collect(),
                    indexes: table.indexes.clone(),
                    references,
                    checks: table.checks.iter().map(|c| c.name(table)).collect(),
                },
            );
        }
        Ok(ConstraintPlan {
            engine: dialect.name(),
            verified: false,
            engine_supports_partial_index: dialect != Dialect::MySql,
            model_supports_partial_index: true,
            models,
        })
    }
}

impl Project {
    /// Inventory the configured engine and model declarations without opening
    /// the database, generating history or inspecting any application data.
    pub fn constraint_plan(&self) -> Result<ConstraintPlan> {
        self.migrations().constraints(self.database_dialect())
    }

    /// Verify an installed managed schema against the migration history and
    /// check that the model's declared indexes are present. This never calls
    /// migration programs, applies DDL or starts the application.
    pub async fn verified_constraints(&self) -> Result<ConstraintPlan> {
        let plan = self.constraint_plan()?;
        let pool = self.catalog_pool().await?;
        self.verify_constraints_on(plan, pool).await
    }

    // The check CLI distinguishes opening the catalog from inspecting an
    // installed schema. Both paths use the same verifier and close its pool.
    pub(crate) async fn verify_constraints_on(
        &self,
        mut plan: ConstraintPlan,
        pool: Pool,
    ) -> Result<ConstraintPlan> {
        let result = plan.verify(&pool, self.migrations()).await;
        pool.close().await;
        result?;
        plan.verified = true;
        Ok(plan)
    }
}

impl ConstraintPlan {
    pub(super) async fn verify(&self, pool: &Pool, migrations: &Migrations) -> Result<()> {
        // A physical index must actually cover the full key, in the
        // declared order. Its name alone cannot prove uniqueness.
        let catalog = catalog::read(pool).await?;
        let mut missing = Vec::new();
        for expected in self.models.values() {
            let Some(table) = catalog.get(&expected.table).filter(|t| t.base_table) else {
                missing.push(format!("{}: missing table", expected.table));
                continue;
            };
            let mut actual = table
                .columns
                .iter()
                .filter_map(|c| c.primary_key.map(|p| (p, &c.name)))
                .collect::<Vec<_>>();
            actual.sort_unstable_by_key(|(p, _)| *p);
            if actual
                .iter()
                .map(|(_, name)| *name)
                .ne(expected.primary_columns.iter())
            {
                missing.push(format!(
                    "{}: primary key mismatch ({})",
                    expected.table,
                    expected.primary_columns.join(", ")
                ));
            }
            // Identity and key columns are necessary but insufficient.
            // The complete journal check below verifies the predicate via
            // sqlite_schema or PostgreSQL's pg_get_indexdef fingerprint.
            for key in &expected.conditional_unique {
                if !table.indexes.iter().any(|i| {
                    i.name == key.index && i.unique && !i.plain && i.columns == key.columns
                }) {
                    missing.push(format!(
                        "{}: missing conditional unique index {} WHERE {}",
                        expected.table, key.index, key.predicate
                    ));
                }
            }
            for (unique, keys) in [(false, &expected.indexes), (true, &expected.unique)] {
                for columns in keys {
                    if !table
                        .indexes
                        .iter()
                        .any(|i| i.plain && i.unique == unique && i.columns == *columns)
                    {
                        let kind = if unique { "unique key" } else { "index" };
                        missing.push(format!(
                            "{}: missing {kind} ({})",
                            expected.table,
                            columns.join(", ")
                        ));
                    }
                }
            }
        }
        // Use the same catalog fingerprint and checked ledger as app
        // startup for the complete schema including checks, references,
        // pending steps, framework modules and drift outside user tables.
        let installed = pool.migrate(migrations, "check").await;
        if missing.is_empty() {
            return installed.map(drop);
        }
        let message = match installed {
            Err(Error::Schema(reason)) => reason,
            Err(error) => return Err(error),
            Ok(_) => "declared constraints are missing".into(),
        };
        Err(Error::Schema(format!("{message}. {}", missing.join("; "))))
    }
}
