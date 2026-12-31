//! Output selections are independent from both input validation and the
//! resource's maximum readable projection. Use the same resolved model keys
//! for SQL selection, field masking, JSON names and the OpenAPI response.
use super::{Error, Field, Model, Policy, ReadSchema, Resource, Result};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Responses {
    list: Option<Output>,
    detail: Option<Output>,
    create: Option<Output>,
    update: Option<Output>,
}

struct Output {
    names: &'static [&'static str],
    columns: Vec<&'static Field>,
}

impl Output {
    fn new<M: Model, S: ReadSchema<M>>() -> Self {
        Self {
            names: S::FIELDS,
            columns: M::FIELDS
                .iter()
                .filter(|f| S::FIELDS.contains(&f.name))
                .collect(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    List,
    Detail,
    Create,
    Update,
}

impl Responses {
    fn output(&self, op: Operation) -> Option<&Output> {
        match op {
            Operation::List => self.list.as_ref(),
            Operation::Detail => self.detail.as_ref(),
            Operation::Create => self.create.as_ref().or(self.detail.as_ref()),
            Operation::Update => self.update.as_ref().or(self.detail.as_ref()),
        }
    }

    pub(super) fn columns(&self, op: Operation) -> Option<&[&'static Field]> {
        self.output(op).map(|o| o.columns.as_slice())
    }

    pub(super) fn describe(
        &self,
        mut fields: crate::spec::Fields,
        op: Operation,
    ) -> crate::spec::Fields {
        fields.output = self.output(op).map(|o| o.names);
        fields
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Select the generated JSON collection's item fields. Does not affect
    /// detail, HTML, admin, custom reports, or the input schema.
    #[must_use]
    pub fn list_as<S: ReadSchema<M>>(mut self) -> Self {
        self.responses.list = Some(Output::new::<M, S>());
        self
    }

    /// Select a JSON detail record. Also the default for JSON writes and
    /// named transitions. A narrower output grants no new field access.
    #[must_use]
    pub fn detail_as<S: ReadSchema<M>>(mut self) -> Self {
        self.responses.detail = Some(Output::new::<M, S>());
        self
    }

    /// Override the POST response only; the create form is unchanged.
    #[must_use]
    pub fn create_as<S: ReadSchema<M>>(mut self) -> Self {
        self.responses.create = Some(Output::new::<M, S>());
        self
    }

    /// Override the PATCH response only; required revisions still apply.
    #[must_use]
    pub fn update_as<S: ReadSchema<M>>(mut self) -> Self {
        self.responses.update = Some(Output::new::<M, S>());
        self
    }

    pub(super) fn validate_responses(&self) -> Result<()> {
        let rules = &self.responses;
        for (action, selection, write) in [
            ("list", &rules.list, false),
            ("detail", &rules.detail, false),
            ("create", &rules.create, true),
            ("update", &rules.update, true),
        ] {
            let Some(output) = selection else { continue };
            let error =
                |why: &str| Error::Schema(format!("{}.{} response: {why}", self.name, action));
            if self.api.is_none() && !self.api_from_name {
                return Err(error("requires a generated JSON API"));
            }
            if self.read_only && write {
                return Err(error("requires a writable resource"));
            }
            let unique: BTreeSet<_> = output.names.iter().copied().collect();
            if !unique.contains("id")
                || unique.len() != output.names.len()
                || output.names.len() != output.columns.len()
                || output.columns.iter().any(|f| !self.readable(f))
            {
                return Err(error(
                    "select id and unique readable fields within the resource",
                ));
            }
        }
        Ok(())
    }
}
