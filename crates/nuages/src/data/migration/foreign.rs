//! An explicit v3 edit changes one relationship without changing the data
//! representation. Replay derives both the direction and target from history.
use super::{Change, Migration, Schema, Table, schema::ident, upgrade::Edit};
use crate::{
    Error, Result,
    data::{Kind, OnDelete},
};

// An explicitly declared (scope, reference) index can remain in place
// throughout the edit. An unscoped or partial index is a different rule.
pub(super) fn supporting_index(table: &Table, field: &str, key: &[String]) -> bool {
    matches!((table.scope.as_deref(), key),
        (Some(scope), [local, column]) if local == scope && column == field)
}

pub(super) fn transform(
    schema: &Schema,
    before: &Table,
    after: &Table,
    column: &str,
) -> Result<Table> {
    let invalid = || {
        Error::Schema(format!(
            "expected an ordinary integer and a restricted reference with matching scope and nullability at {}.{column}. Only the exact scope and reference index may involve this field",
            before.name
        ))
    };
    let source = before.column(column)?;
    let destination = after.column(column)?;
    let (number, reference) = match (source.kind, destination.kind) {
        (Kind::Integer, Kind::Ref) => (source, destination),
        (Kind::Ref, Kind::Integer) => (destination, source),
        _ => return Err(invalid()),
    };
    if before.scope != after.scope
        || before.scope.as_deref() == Some(column)
        || before.unique.iter().flatten().any(|key| key == column)
        || before.indexes.iter().any(|key| {
            key.iter().any(|name| name == column) && !supporting_index(before, column, key)
        })
        || number.unique
        || number.min.is_some()
        || number.default.is_some()
        || number.literal_default.is_some()
        || number.max_len.is_some()
        || number.on_delete.is_some()
        || number.target.is_some()
    {
        return Err(invalid());
    }
    let parent = schema
        .table(reference.target.as_deref().ok_or_else(invalid)?)
        .ok_or_else(|| Error::Schema("the referenced model must already exist".into()))?;
    // Validate the prospective relationship against the original scope
    // roots even when the source column is still an integer.
    if parent.column("id")?.kind != Kind::Key
        || schema.scope_pair(before, reference)?.is_some() != before.scope.is_some()
    {
        return Err(invalid());
    }
    let mut expected = number.clone();
    expected.kind = Kind::Ref;
    expected.target = Some(parent.name.clone());
    expected.on_delete = Some(OnDelete::Restrict);
    if &expected != reference {
        return Err(invalid());
    }
    let mut mapped = before.clone();
    *mapped
        .columns
        .iter_mut()
        .find(|c| c.name == column)
        .ok_or(Error::Internal)? = destination.clone();
    Ok(mapped)
}

pub(super) struct Link {
    pub table: String,
    pub primary: Kind,
    pub column: String,
    pub parent: String,
    // Physical source and destination columns, which may have different names.
    pub scope: Option<(String, String)>,
    pub adding: bool,
}

impl Migration {
    pub(super) fn foreign_key(&self) -> Result<Option<Link>> {
        let [Change::Transform { model, edits }] = self.operations.as_slice() else {
            return Ok(None);
        };
        let [Edit::ForeignKey { column }] = edits.as_slice() else {
            return Ok(None);
        };
        let table = &self.after.models[model];
        let old = self.before.models[model].column(column)?;
        let new = table.column(column)?;
        let reference = if new.kind == Kind::Ref { new } else { old };
        let scope = self
            .after
            .scope_pair(table, reference)?
            .map(|(local, remote)| (local.to_owned(), remote.to_owned()));
        Ok(Some(Link {
            table: table.name.clone(),
            primary: table.column("id")?.kind,
            column: column.clone(),
            parent: reference.target.clone().ok_or(Error::Internal)?,
            scope,
            adding: new.kind == Kind::Ref,
        }))
    }
}

impl Link {
    pub fn probe(&self) -> String {
        let table = ident(&self.table);
        let field = ident(&self.column);
        let parent = ident(&self.parent);
        let scope = self
            .scope
            .as_ref()
            .map(|(local, remote)| format!(" AND p.{} = c.{}", ident(remote), ident(local)))
            .unwrap_or_default();
        // A Ref also requires a positive key, including on MySQL where the
        // AUTO_INCREMENT target cannot carry a positive-key CHECK.
        format!(
            "SELECT c.id FROM {table} AS c WHERE c.{field} IS NOT NULL AND \
             (c.{field} <= 0 OR NOT EXISTS (SELECT 1 FROM {parent} AS p WHERE p.id = c.{field}{scope})) \
             ORDER BY c.id LIMIT 1"
        )
    }

    pub fn verify(&self, orphan: Option<crate::db::Row>) -> Result<()> {
        let Some(row) = orphan else { return Ok(()) };
        let id = super::diagnostic_id(&row, 0, self.primary)?;
        let scope = if self.scope.is_some() {
            " in the same organization"
        } else {
            ""
        };
        Err(Error::Schema(format!(
            "orphan row for FOREIGN KEY {}.{} -> {}.id{scope} (row id {id}). Repair the reference and retry the migration",
            self.table, self.column, self.parent
        )))
    }
}
