//! Change only the interpretation of a signed integer. Never cast, rescale
//! or guess units from row values. The snapshots fix the exact type in both
//! directions, including the decimal scale even when its range is unchanged.
use super::{Migration, Table, keys::ConstraintProbe, schema::ident, upgrade::Edit};
use crate::{Error, Result, data::Kind};

#[cfg(test)]
pub(super) mod tests;

pub(super) fn transform(
    before: &Table,
    after: &Table,
    mapped: &mut Table,
    edit: &Edit,
) -> Result<()> {
    let field = edit.destination();
    let source = before.column(field)?;
    let target = after.column(field)?;
    let (integer, encoded) = match edit {
        Edit::FromUnits { .. } => (source, target),
        Edit::ToUnits { .. } => (target, source),
        _ => return Err(Error::Internal),
    };
    let invalid = |reason: &str| Error::Schema(format!("{}.{field}: {reason}", before.name));
    if integer.kind != Kind::Integer
        || !matches!(
            encoded.kind,
            Kind::Decimal { .. } | Kind::Date | Kind::LocalTime | Kind::UtcDateTime
        )
        || encoded.kind.encoded_range().is_err()
    {
        return Err(invalid(
            "expected i64 and a decimal, date, local time or UTC timestamp in the declared direction",
        ));
    }
    let mut expected = integer.clone();
    expected.kind = encoded.kind;
    if expected != *encoded {
        return Err(invalid(
            "keep nullability and all other field rules unchanged",
        ));
    }
    if integer.unique
        || integer.min.is_some()
        || integer.max_len.is_some()
        || integer.default.is_some()
        || integer.literal_default.is_some()
        || integer.target.is_some()
        || integer.on_delete.is_some()
        || [before, after].iter().any(|t| {
            t.scope.as_deref() == Some(field)
                || t.unique
                    .iter()
                    .chain(&t.indexes)
                    .flatten()
                    .any(|c| c == field)
                || t.conditional_uses(field)
                || t.checks.iter().any(|expr| expr.uses(field))
        })
    {
        return Err(invalid(
            "change units only on ordinary columns without keys, indexes, checks or defaults",
        ));
    }
    let column = mapped
        .columns
        .iter_mut()
        .find(|c| c.name == field)
        .ok_or(Error::Internal)?;
    column.kind = target.kind;
    Ok(())
}

impl Migration {
    pub(super) fn unit_check(&self, model: &str, edit: &Edit) -> Result<Option<ConstraintProbe>> {
        let (schema, direction) = match edit {
            Edit::FromUnits { .. } => (&self.after, "integer to"),
            Edit::ToUnits { .. } => (&self.before, "integer from"),
            Edit::Precision { .. } => (&self.after, "precision change to"),
            _ => return Ok(None),
        };
        let table = &schema.models[model];
        let field = edit.destination();
        let kind = table.column(field)?.kind;
        let (min, max) = kind.encoded_range()?;
        let units = match kind {
            Kind::Decimal { precision, scale } => {
                format!("Decimal<{precision},{scale}> scaled units")
            }
            Kind::Date => "Date days since 1970-01-01".into(),
            Kind::LocalTime => "LocalTime microseconds since midnight".into(),
            Kind::UtcDateTime => "UtcDateTime microseconds since the Unix epoch".into(),
            _ => return Err(Error::Internal),
        };
        // Validate before adding a bound and before removing it. A NULL is
        // preserved. On failure report only the key, not the original value.
        let label = format!("{field} ({direction} {units})");
        let condition = format!("({} BETWEEN {min} AND {max})", ident(field));
        ConstraintProbe::condition(table, &label, &condition).map(Some)
    }
}
