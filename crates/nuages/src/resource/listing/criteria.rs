//! The SQL predicate, row-policy recheck and visible controls share the
//! same declarations. Checking a named link validates only its shape.
use super::{
    Actor, Admin, Column, Context, Error, Field, FieldAccess, Fields, Filter, Model, Ordered,
    Policy, Result,
};

type Permit = fn(&Actor) -> bool;

fn permitted(request: Option<&Context>, permit: Option<Permit>) -> bool {
    request.is_none_or(|ctx| permit.is_none_or(|test| ctx.actor().is_some_and(test)))
}

#[derive(Clone, Copy)]
pub(super) struct Search {
    pub field: &'static Field,
    pub exact: bool,
    permit: Option<Permit>,
}

impl Search {
    pub(super) fn contains(field: &'static Field) -> Self {
        Self {
            field,
            exact: false,
            permit: None,
        }
    }

    pub(super) fn allowed<M>(&self, request: Option<&Context>, access: &FieldAccess<M>) -> bool {
        access.permits(self.field) && permitted(request, self.permit)
    }

    pub(super) fn filter<M: Policy<Site>, Site>(&self, value: &str) -> Result<Filter<M>> {
        let matches = if self.exact {
            Filter::exact_text(self.field, value)?
        } else {
            Filter::contains(self.field, value)?
        };
        Ok(
            match crate::resource::mask::visibility::<M, Site>(&[self.field]) {
                Some(guard) => matches.and(guard),
                None => matches,
            },
        )
    }

    pub(super) fn matches(&self, value: &str, needle: &str) -> bool {
        if self.exact {
            value == needle
        } else {
            value.contains(needle)
        }
    }
}

impl<M> Admin<M> {
    /// Add a literal, case-sensitive whole-value match to admin `q` for
    /// permitted staff. Other configured search fields still participate.
    /// This never grants read access to an otherwise hidden field.
    pub fn search_exact_if(
        mut self,
        text: Column<M, impl Ordered<Bound = String>>,
        permit: fn(&Actor) -> bool,
    ) -> Self {
        self.listing.search.push(Search {
            field: text.field(),
            exact: true,
            permit: Some(permit),
        });
        self
    }
}

pub(super) struct Condition<M> {
    pub key: &'static str,
    pub label: &'static str,
    pub fields: Fields,
    filter: Filter<M>,
    permit: Option<Permit>,
}

impl<M> Condition<M> {
    pub(super) fn allowed(&self, request: Option<&Context>, access: &FieldAccess<M>) -> bool {
        !self.fields.is_empty()
            && self.fields.iter().all(|f| access.permits(f))
            && permitted(request, self.permit)
    }

    pub(super) fn selected(&self, value: &str) -> Result<Option<Filter<M>>> {
        Ok(match value {
            "" => None,
            "true" => Some(self.filter.clone()),
            "false" => Some(!self.filter.clone()),
            _ => return Err(Error::Invalid("condition expects true or false")),
        })
    }
}

impl<M: Model> Admin<M> {
    /// Add an admin-only yes/no filter over selected readable scalar columns.
    /// `?key=true` applies the predicate. `?key=false` applies its SQL NOT.
    /// SQL UNKNOWN matches neither choice. Empty or omitted means all rows.
    pub fn condition(self, key: &'static str, label: &'static str, predicate: Filter<M>) -> Self {
        self.add_condition(key, label, predicate, None)
    }

    /// As [Self::condition], but omit the control and reject the query key
    /// for staff who do not pass this additional check.
    pub fn condition_if(
        self,
        key: &'static str,
        label: &'static str,
        predicate: Filter<M>,
        permit: fn(&Actor) -> bool,
    ) -> Self {
        self.add_condition(key, label, predicate, Some(permit))
    }

    fn add_condition(
        mut self,
        key: &'static str,
        label: &'static str,
        filter: Filter<M>,
        permit: Option<Permit>,
    ) -> Self {
        // Registration rejects non-local predicates and constants alike.
        // No caller-supplied dependency list can omit a hidden operand.
        let fields = filter.local_fields().unwrap_or_default();
        self.listing.conditions.push(Condition {
            key,
            label,
            fields,
            filter,
            permit,
        });
        self
    }
}
