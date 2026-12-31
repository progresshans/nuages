//! Explicit, project-local read mappings. These declarations never enter
//! the application's model registry, migration plan or HTTP resources.
use super::{Error, Project, Result, TxMode, draft, read_on};
use crate::{
    app::ModelAccess,
    data::{
        Model, Transaction,
        migration::schema::{Schema, Table},
    },
};
use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

mod compare;
mod native;
pub use native::NativeRead;
#[cfg(test)]
pub(super) mod tests;

/// A trusted local selection of external tables. Only the types listed on
/// this handle can be used by [Self::read]. Map referenced models too.
#[must_use]
pub struct Existing<'project> {
    project: &'project Project,
    models: Vec<Mapping>,
}

struct Mapping {
    label: &'static str,
    table: &'static str,
    model: TypeId,
    audited: bool,
    partial: bool,
    declaration: fn() -> Result<Table>,
}

/// Structural compatibility for reading, not an installation or migration
/// baseline. A match does not prove the data values, defaults, SQL checks,
/// privileges, triggers, collation or the business meaning of encoded values.
#[derive(Debug, Default, serde::Serialize)]
#[non_exhaustive]
pub struct ExistingComparison {
    /// Incompatible declared columns, primary keys, references or indexes.
    pub differences: Vec<String>,
    /// Physical details outside the checked read contract.
    pub warnings: Vec<String>,
    /// Extra physical columns excluded by an explicit partial read declaration,
    /// grouped by physical table. An omitted primary key is always a mismatch.
    pub omitted_columns: BTreeMap<String, Vec<String>>,
}

impl ExistingComparison {
    pub fn is_compatible(&self) -> bool {
        self.differences.is_empty()
    }
}

impl Project {
    /// Select external models for read-only inspection by a trusted operator.
    /// No migration or server startup is needed. This is not an actor-bound
    /// resource and must not be used to implement unfiltered HTTP endpoints.
    pub fn existing(&self) -> Existing<'_> {
        Existing {
            project: self,
            models: vec![],
        }
    }
}

impl Existing<'_> {
    /// Include one external storage type. The project's own tables and
    /// required-audit models cannot be accessed through another declaration.
    pub fn model<M: Model>(self) -> Self {
        self.include::<M>(false)
    }

    /// Read a subset of one external table. Declare the entire primary key
    /// and all columns the application needs, including any scope and
    /// references it uses. Additional non-key columns are reported but
    /// never selected. Other [Self::model] declarations remain strict.
    /// This grants neither writes nor a migration baseline.
    pub fn partial<M: Model>(self) -> Self {
        self.include::<M>(true)
    }

    /// Compare every column and the complete ordered primary key of an
    /// external natural-key table. This never acquires write authority.
    pub fn composite<M: crate::data::CompositeModel>(self) -> Self {
        self.include_composite::<M>(false)
    }

    /// Allow omitted payload columns while requiring the whole primary key.
    pub fn partial_composite<M: crate::data::CompositeModel>(self) -> Self {
        self.include_composite::<M>(true)
    }

    fn include_composite<M: crate::data::CompositeModel>(mut self, partial: bool) -> Self {
        self.models.push(Mapping {
            partial,
            label: M::NAME,
            table: M::TABLE,
            model: TypeId::of::<M>(),
            audited: false,
            declaration: Table::from_composite::<M>,
        });
        self
    }

    fn include<M: Model>(mut self, partial: bool) -> Self {
        self.models.push(Mapping {
            partial,
            label: M::NAME,
            table: M::TABLE,
            model: TypeId::of::<M>(),
            audited: M::AUDIT_REQUIRED,
            declaration: Table::from_model::<M>,
        });
        self
    }

    fn declarations(&self) -> Result<(Schema, ModelAccess, BTreeSet<&'static str>)> {
        if self.models.is_empty() {
            return Err(Error::Invalid("select at least one existing model"));
        }
        let managed = self.project.migrations().schema()?;
        let objects = managed.catalog()?;
        let mut schema = Schema::default();
        let mut storage = ModelAccess::default();
        let mut partial = BTreeSet::new();
        for item in &self.models {
            if item.audited
                || draft::reserved(item.table)
                || managed.models.contains_key(item.label)
                || objects
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case(item.table))
            {
                return Err(Error::Forbidden);
            }
            if !draft::identifier(item.table)
                || !storage.direct.insert(item.model)
                || schema
                    .models
                    .insert(item.label.into(), (item.declaration)()?)
                    .is_some()
            {
                return Err(Error::Invalid("ambiguous existing model"));
            }
            // Collections are always native. Their normal read path already
            // converts the physical type after applying native predicates.
            if schema.models[item.label]
                .columns
                .iter()
                .any(|c| c.native && !matches!(c.kind, crate::data::Kind::Pg(_)))
            {
                return Err(Error::Schema(format!(
                    "{}: managed native columns cannot be rebound to an external table. Declare a separate read model with existing().native()",
                    item.label
                )));
            }
            if item.partial {
                partial.insert(item.table);
            }
        }
        // Reuse the regular validation of references, scopes, column and
        // index identities. The result stays in memory and is never applied.
        schema.catalog()?;
        Ok((schema, storage, partial))
    }

    async fn snapshot<T>(
        &self,
        native: Option<&native::Layout>,
        work: impl AsyncFnOnce(&mut Transaction, ExistingComparison) -> Result<T>,
    ) -> Result<T> {
        let (expected, access, partial) = self.declarations()?;
        let pool = self.project.catalog_pool().await?;
        let access = Arc::new(access);
        let mut tx = Transaction::begin(&pool, access.clone(), TxMode::Snapshot, None).await?;
        let result = async {
            let actual = read_on(tx.connection_mut()).await?;
            let report = compare::models(pool.dialect(), &expected, &actual, &partial, native)?;
            work(&mut tx, report).await
        }
        .await;
        // Do not wait for an escaped lease or finalize a different unit
        // of work if application code exchanged the borrowed transaction.
        if !Arc::ptr_eq(&access, &tx.storage) {
            return Err(Error::Forbidden);
        }
        let closed = tx.rollback().await;
        pool.close().await;
        result.and_then(|value| closed.map(|_| value))
    }

    /// Compare model declarations with catalog metadata without reading rows.
    pub async fn compare(&self) -> Result<ExistingComparison> {
        self.snapshot(None, async |_, report| Ok(report)).await
    }

    /// Recheck the mapped tables and run queries on that same read-only
    /// snapshot. Any incompatibility prevents the callback from running.
    /// Scoped models still require [Transaction::scope]. Only direct storage
    /// queries are available. No resource registry or commit handle is given.
    pub async fn read<T>(
        &self,
        work: impl AsyncFnOnce(&mut Transaction) -> Result<T>,
    ) -> Result<T> {
        self.snapshot(None, async move |tx, report| {
            if !report.is_compatible() {
                return Err(Error::Schema(report.differences.join(". ")));
            }
            work(tx).await
        })
        .await
    }
}
