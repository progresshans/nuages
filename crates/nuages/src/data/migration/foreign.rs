//! An explicit v3 edit changes one relationship without changing the data
//! representation. Replay derives both the direction and target from history.
use super::{Change, Migration, Schema, Table, schema::ident, upgrade::Edit};
use crate::{
    Error, Result,
    data::{Kind, OnDelete},
};

pub(super) fn transform(
    schema: &Schema,
    before: &Table,
    after: &Table,
    column: &str,
) -> Result<Table> {
    let invalid = || {
        Error::Schema(format!(
            "expected an ordinary integer and a restricted reference with matching nullability at {}.{column}, outside scopes, keys and indexes",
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
    if before.scope.is_some()
        || before
            .unique
            .iter()
            .chain(&before.indexes)
            .flatten()
            .any(|key| key == column)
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
        .models
        .values()
        .find(|t| reference.target.as_deref() == Some(t.name.as_str()))
        .ok_or_else(|| Error::Schema("the referenced model must already exist".into()))?;
    if parent.scope.is_some() || parent.column("id")?.kind != Kind::Key {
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
        Ok(Some(Link {
            table: table.name.clone(),
            primary: table.column("id")?.kind,
            column: column.clone(),
            parent: new
                .target
                .as_ref()
                .or(old.target.as_ref())
                .ok_or(Error::Internal)?
                .clone(),
            adding: new.kind == Kind::Ref,
        }))
    }
}

impl Link {
    pub fn probe(&self) -> String {
        let table = ident(&self.table);
        let field = ident(&self.column);
        let parent = ident(&self.parent);
        // A Ref also requires a positive key, including on MySQL where the
        // AUTO_INCREMENT target cannot carry a positive-key CHECK.
        format!(
            "SELECT c.id FROM {table} AS c WHERE c.{field} IS NOT NULL AND \
             (c.{field} <= 0 OR NOT EXISTS (SELECT 1 FROM {parent} AS p WHERE p.id = c.{field})) \
             ORDER BY c.id LIMIT 1"
        )
    }

    pub fn verify(&self, orphan: Option<crate::db::Row>) -> Result<()> {
        let Some(row) = orphan else { return Ok(()) };
        let id = super::diagnostic_id(&row, 0, self.primary)?;
        Err(Error::Schema(format!(
            "orphan row for FOREIGN KEY {}.{} -> {}.id (row id {id}). Repair the reference and retry the migration",
            self.table, self.column, self.parent
        )))
    }
}
