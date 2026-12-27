//! An explicit v3 edit changes one relationship without changing the data
//! representation. Replay derives both the direction and target from history.
use super::{
    Change, Migration, Schema, Table,
    schema::{Column, ident},
    upgrade::Edit,
};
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
            "expected a restricted reference at {}.{column} with unchanged key type, scope and nullability. Attach or detach only an ordinary integer with at most an exact scope and reference index",
            before.name
        ))
    };
    let source = before.column(column)?;
    let destination = after.column(column)?;
    if before.scope != after.scope || before.scope.as_deref() == Some(column) {
        return Err(invalid());
    }
    // Both parents must already exist in the original schema. scope_pair
    // verifies the key type and compares the two organization roots even
    // when the corresponding scope columns have different names.
    let validate = |reference: &Column| -> Result<()> {
        let target = reference.target.as_deref().ok_or_else(invalid)?;
        if schema.table(target).is_none() {
            return Err(Error::Schema(
                "the referenced model must already exist".into(),
            ));
        }
        if reference.on_delete != Some(OnDelete::Restrict)
            || schema.scope_pair(before, reference)?.is_some() != before.scope.is_some()
        {
            return Err(invalid());
        }
        Ok(())
    };
    if source.kind.is_ref() && destination.kind.is_ref() {
        // A replacement leaves the column, indexes and uniqueness intact.
        // Never reinterpret values as another key type or a new scope.
        validate(source)?;
        validate(destination)?;
        let mut expected = source.clone();
        expected.target.clone_from(&destination.target);
        if source.target == destination.target || &expected != destination {
            return Err(invalid());
        }
    } else {
        let (number, reference) = match (source.kind, destination.kind) {
            (Kind::Integer, Kind::Ref) => (source, destination),
            (Kind::Ref, Kind::Integer) => (destination, source),
            _ => return Err(invalid()),
        };
        if before.conditional_uses(column)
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
        validate(reference)?;
        let mut expected = number.clone();
        expected.kind = Kind::Ref;
        expected.target.clone_from(&reference.target);
        expected.on_delete = Some(OnDelete::Restrict);
        if &expected != reference {
            return Err(invalid());
        }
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
    integer: bool,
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
        let adding = new.kind.is_ref();
        let reference = if adding { new } else { old };
        Link::new(&self.after, table, reference, adding).map(Some)
    }
}

impl Link {
    pub(super) fn new(
        schema: &Schema,
        table: &Table,
        reference: &Column,
        adding: bool,
    ) -> Result<Self> {
        let scope = schema
            .scope_pair(table, reference)?
            .map(|(local, remote)| (local.to_owned(), remote.to_owned()));
        Ok(Self {
            table: table.name.clone(),
            primary: table.column("id")?.kind,
            column: reference.name.clone(),
            parent: reference.target.clone().ok_or(Error::Internal)?,
            integer: reference.kind == Kind::Ref,
            scope,
            adding,
        })
    }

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
        let positive = if self.integer {
            format!("c.{field} <= 0 OR ")
        } else {
            String::new()
        };
        format!(
            "SELECT c.id FROM {table} AS c WHERE c.{field} IS NOT NULL AND \
             ({positive}NOT EXISTS (SELECT 1 FROM {parent} AS p WHERE p.id = c.{field}{scope})) \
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
