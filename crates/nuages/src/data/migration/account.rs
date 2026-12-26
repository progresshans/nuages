//! Change only a reference to the original account table. A private
//! principal is never cast to a UUID or matched by a mutable display name.
use super::{
    Schema, Table,
    schema::{ident, module_object},
    upgrade::Edit,
};
use crate::{
    Error, Result,
    data::{Kind, OnDelete},
};

pub(super) fn transform(
    schema: &Schema,
    before: &Table,
    after: &Table,
    edits: &[Edit],
) -> Result<Table> {
    let public = schema.uuid_identity()?.ok_or_else(|| {
        Error::Schema(
            "prepare and apply UUID identities with the integer-account release first".into(),
        )
    })?;
    let legacy = schema
        .modules
        .get("accounts")
        .and_then(super::Module::legacy)
        .and_then(|sql| sql.split(';').next())
        .ok_or_else(|| Error::Schema("missing account module".into()))?;
    let (principal, true) = module_object(legacy)? else {
        return Err(Error::Schema("invalid principal table".into()));
    };
    let mut mapped = before.clone();
    for edit in edits {
        let Edit::AccountUuid { column } = edit else {
            return Err(Error::Schema(
                "record account conversions separately".into(),
            ));
        };
        let invalid = || {
            Error::Schema(format!(
                "{}.{column} must change from the principal to the prepared UUID account with identical nullability, keys and RESTRICT",
                before.name
            ))
        };
        let previous = mapped
            .columns
            .iter_mut()
            .find(|c| c.name == *column)
            .ok_or_else(invalid)?;
        if previous.kind != Kind::Ref
            || previous.target.as_deref() != Some(principal)
            || previous.on_delete != Some(OnDelete::Restrict)
            || before.scope.as_deref() == Some(column)
        {
            return Err(invalid());
        }
        previous.kind = Kind::UuidRef;
        previous.target = Some(public.into());
        if previous != after.column(column)? {
            return Err(invalid());
        }
    }
    Ok(mapped)
}

// A missing mapping must abort before a nullable FK could become NULL.
// Include every non-null owner; an inactive account still owns its rows.
pub(super) fn probe(table: &str, column: &str, public: &str) -> String {
    let table = ident(table);
    let column = ident(column);
    let identity = ident(public);
    format!(
        "SELECT src.id FROM {table} AS src LEFT JOIN {identity} AS mapped ON mapped.principal_id=src.{column} \
        WHERE src.{column} IS NOT NULL AND mapped.id IS NULL LIMIT 1"
    )
}

#[cfg(test)]
pub(super) mod tests;
