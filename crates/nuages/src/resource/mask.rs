//! A column predicate receives no mutable access mask. Its only possible
//! effect is to suppress the column it was constructed from.
use super::{Actor, Column, Field, Policy, RowAccess};
use crate::{Error, Result};

/// A per-record restriction declared in [Policy::FIELD_MASKS].
pub struct FieldMask<M> {
    field: &'static Field,
    hide: fn(&M, Option<&Actor>) -> bool,
}

impl<M, T> Column<M, T> {
    /// Hide this field (including writes to it) on matching records.
    /// Multiple predicates can only add restrictions. Keep them pure.
    pub const fn hide_if(self, hide: fn(&M, Option<&Actor>) -> bool) -> FieldMask<M> {
        FieldMask {
            field: self.field(),
            hide,
        }
    }
}

pub(super) fn validate<M: Policy<Site>, Site>() -> Result<()> {
    for mask in M::FIELD_MASKS {
        if !M::field(mask.field.name).is_ok_and(|field| field == mask.field) {
            return Err(Error::Schema(format!(
                "{}.{}: expected a local column for the field mask",
                M::NAME,
                mask.field.name
            )));
        }
    }
    Ok(())
}

/// Whether this input can change visibility after SQL. An unrestricted
/// callback can suppress any input even if specific masks also exist.
pub(super) fn affects<M: Policy<Site>, Site>(field: &Field) -> bool {
    M::ROW_ACCESS.is_some()
        || M::FIELD_MASKS
            .iter()
            .any(|mask| mask.field.name == field.name)
}

/// The complete output decision, independent of the columns used to filter.
/// Run the unrestricted callback first because it can replace the entire
/// mask. FieldAccess::with_row adds the actor's restrictions afterwards.
pub(super) fn rule<M: Policy<Site>, Site>() -> Option<RowAccess<M>> {
    if M::FIELD_MASKS.is_empty() {
        return M::ROW_ACCESS;
    }
    Some(|row, actor, fields| {
        if let Some(rule) = M::ROW_ACCESS {
            rule(row, actor, fields);
        }
        for mask in M::FIELD_MASKS {
            if (mask.hide)(row, actor) {
                fields.hidden.insert(mask.field.name);
            }
        }
    })
}
