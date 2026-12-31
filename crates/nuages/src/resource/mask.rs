//! The same local flag governs SQL membership and the final field mask.
//! Arbitrary Rust predicates are evaluated only on the complete record.
use super::{Actor, Column, Field, Filter, Kind, Policy, RowAccess};
use crate::{Error, Result};

/// A per-record restriction declared in [Policy::FIELD_MASKS].
pub struct FieldMask<M> {
    field: &'static Field,
    condition: Condition<M>,
}

enum Condition<M> {
    Hide(fn(&M, Option<&Actor>) -> bool),
    Visible(Column<M, bool>, bool),
}

impl<M, T> Column<M, T> {
    /// Hide this field (including writes to it) on matching records.
    /// Multiple predicates can only add restrictions. Keep them pure.
    pub const fn hide_if(self, hide: fn(&M, Option<&Actor>) -> bool) -> FieldMask<M> {
        FieldMask {
            field: self.field(),
            condition: Condition::Hide(hide),
        }
    }

    /// Allow this field only on records where the local flag is true.
    /// Lists can enforce the rule in SQL before pagination. Other rules
    /// (including the actor's field restrictions) still apply.
    pub const fn visible_when(self, flag: Column<M, bool>) -> FieldMask<M> {
        FieldMask {
            field: self.field(),
            condition: Condition::Visible(flag, true),
        }
    }

    /// Hide this field when the local flag is true. See [Self::visible_when].
    pub const fn hide_when(self, flag: Column<M, bool>) -> FieldMask<M> {
        FieldMask {
            field: self.field(),
            condition: Condition::Visible(flag, false),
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
        if let Condition::Visible(flag, _) = mask.condition {
            let field = flag.field();
            if field.kind != Kind::Bool
                || field.nullable
                || !M::field(field.name).is_ok_and(|local| local == field)
            {
                return Err(Error::Schema(format!(
                    "{}.{}: field visibility requires a local non-null boolean",
                    M::NAME,
                    mask.field.name
                )));
            }
        }
    }
    Ok(())
}

/// Can this column vary by record? Typed projections must never disclose
/// a conditionally hidden value, regardless of how the input was filtered.
pub(super) fn affects<M: Policy<Site>, Site>(field: &Field) -> bool {
    M::ROW_ACCESS.is_some() || declared::<M, Site>(field)
}

/// These masks identify the affected column at registration. A general
/// ROW_ACCESS callback, in contrast, may depend on the row and actor.
pub(super) fn declared<M: Policy<Site>, Site>(field: &Field) -> bool {
    M::FIELD_MASKS
        .iter()
        .any(|mask| mask.field.name == field.name)
}

/// Whether a required input can still disappear after [visibility].
pub(super) fn needs_row<M: Policy<Site>, Site>(field: &Field) -> bool {
    M::ROW_ACCESS.is_some()
        || M::FIELD_MASKS.iter().any(|mask| {
            mask.field.name == field.name && matches!(mask.condition, Condition::Hide(_))
        })
}

/// Every field in this slice must be visible. For a text search call this
/// separately on each branch of the disjunction, never on all search fields.
pub(super) fn visibility<M: Policy<Site>, Site>(fields: &[&Field]) -> Option<Filter<M>> {
    M::FIELD_MASKS
        .iter()
        .filter_map(|mask| match mask.condition {
            Condition::Visible(flag, value) if fields.contains(&mask.field) => Some(flag.eq(value)),
            _ => None,
        })
        .reduce(Filter::and)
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
            let hide = match mask.condition {
                Condition::Hide(hide) => hide(row, actor),
                Condition::Visible(flag, value) => row.value(flag.field()).as_bool() != Some(value),
            };
            if hide {
                fields.hidden.insert(mask.field.name);
            }
        }
    })
}
