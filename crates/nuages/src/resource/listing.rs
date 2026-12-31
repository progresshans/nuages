//! Query controls for generated lists. The admin can opt into a wider
//! selection without changing the public list or its OpenAPI contract.
mod criteria;
use super::{
    Admin, Column, Context, Field, FieldAccess, Filter, Kind, Model, Order, Policy, QuerySet,
    Resource,
};
use crate::{Error, Result, auth::Actor, data::Ordered, input};
use criteria::{Condition, Search};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Fields = Vec<&'static Field>;

pub(super) struct Settings<M> {
    search: Vec<Search>,
    conditions: Vec<Condition<M>>,
    filters: Fields,
    filter_keys: BTreeMap<&'static str, &'static str>,
    sortable: Fields,
}

impl<M> Default for Settings<M> {
    fn default() -> Self {
        Self {
            search: vec![],
            conditions: vec![],
            filters: vec![],
            filter_keys: BTreeMap::new(),
            sortable: vec![],
        }
    }
}

impl<M> Settings<M> {
    pub(super) fn editor_columns(&mut self, search: Fields, filters: Fields, sortable: Fields) {
        self.search.extend(search.into_iter().map(Search::contains));
        self.filters.extend(filters);
        self.sortable.extend(sortable);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.search.is_empty()
            && self.filters.is_empty()
            && self.sortable.is_empty()
            && self.conditions.is_empty()
    }

    fn add_filter(&mut self, field: &'static Field, key: Option<&'static str>) {
        self.filters.push(field);
        if let Some(key) = key {
            self.filter_keys.insert(field.name, key);
        }
    }
}

// Both builders expose inherent methods so callers need no extra trait import.
// Each writes to its own settings. Inheritance is decided by controls().
macro_rules! list_columns {
    () => {
        /// Add a text column to `q`. Any visible match qualifies. On an admin,
        /// the first search declaration replaces the inherited search columns.
        pub fn search(mut self, text: Column<M, impl Ordered<Bound = String>>) -> Self {
            self.listing.search.push(Search::contains(text.field()));
            self
        }

        /// Add an exact-match list filter under the public column name.
        /// All supplied filters must match. The first admin filter declaration
        /// replaces inherited filters and does not affect the public API.
        pub fn filter_by<T>(mut self, column: Column<M, T>) -> Self {
            self.listing.add_filter(column.field(), None);
            self
        }

        /// Choose a query key without changing the JSON or form field name.
        pub fn filter_by_as<T>(mut self, column: Column<M, T>, key: &'static str) -> Self {
            self.listing.add_filter(column.field(), Some(key));
            self
        }

        /// Allow `sort=name` or `sort=-name` to replace the list's default order.
        /// The first admin declaration replaces the inherited sortable columns.
        pub fn sortable<T>(mut self, column: Column<M, T>) -> Self {
            self.listing.sortable.push(column.field());
            self
        }
    };
}

impl<M, Site> Resource<M, Site> {
    list_columns!();
}

impl<M> Admin<M> {
    list_columns!();
}

struct Controls<'a, M> {
    search: &'a [Search],
    conditions: &'a [Condition<M>],
    filters: &'a [&'static Field],
    sortable: &'a [&'static Field],
    related: &'a [super::standalone::Reference],
    custom: bool,
}

impl<M> Controls<'_, M> {
    fn searches(&self) -> bool {
        !self.search.is_empty() || !self.related.is_empty()
    }
    fn sorts(&self) -> bool {
        !self.sortable.is_empty() || !self.related.is_empty()
    }
    fn reference(&self, name: &str) -> Option<&super::standalone::Reference> {
        self.related.iter().find(|r| r.path.via.name == name)
    }
}

#[derive(Default)]
pub(super) struct Inputs<'a> {
    required: Fields,
    search: Option<(&'a str, Vec<Search>)>,
}

struct Criteria<'a, M> {
    order: Option<Order<M>>,
    filters: Vec<Filter<M>>,
    inputs: Inputs<'a>,
}

impl Inputs<'_> {
    // Reports, narrowed views and per-parent previews can add required
    // inputs after preparing the query. Bind their guards at the same time.
    pub(super) fn require<M: Policy<Site>, Site>(
        &mut self,
        query: &mut QuerySet<M>,
        fields: Fields,
    ) {
        if let Some(guard) = super::mask::visibility::<M, Site>(&fields) {
            *query = query.refine(guard);
        }
        self.required.extend(fields);
    }

    // The caller has already checked the actor's access to every input
    // (including sort and the actual search disjunction) before building SQL.
    pub(super) fn row_rule<M: Policy<Site>, Site>(&self) -> Option<super::RowAccess<M>> {
        let rule = super::mask::rule::<M, Site>()?;
        self.required
            .iter()
            .copied()
            .chain(
                self.search
                    .iter()
                    .flat_map(|(_, columns)| columns.iter().map(|s| s.field)),
            )
            .any(super::mask::needs_row::<M, Site>)
            .then_some(rule)
    }

    pub(super) fn permits<M: Model>(&self, row: &M, access: &FieldAccess<M>) -> bool {
        if !self.required.iter().all(|f| access.permits(f)) {
            return false;
        }
        let Some((needle, fields)) = &self.search else {
            return true;
        };
        // SQL already matched at least one column. If a row mask removed
        // any of them, recheck the same match mode on visible values.
        fields.iter().all(|search| access.permits(search.field))
            || fields.iter().any(|search| {
                access.permits(search.field)
                    && row
                        .value(search.field)
                        .as_str()
                        .is_some_and(|text| search.matches(text, needle))
            })
    }
}

fn blank_options(field: &Field) -> &'static [&'static str] {
    match (field.kind, field.nullable) {
        (Kind::Bool, _) => &[],
        (Kind::Text | Kind::Binary, true) => &["null", "empty"],
        (Kind::Text | Kind::Binary, false) => &["empty"],
        (_, true) => &["null"],
        _ => &[],
    }
}

fn filter_value(
    values: &input::Fields,
    field: &Field,
    name: &str,
    blank: bool,
    value: &str,
) -> Result<Option<Value>> {
    let invalid = || Error::Invalid("list filter");
    if blank && blank_options(field).is_empty() {
        return Err(invalid());
    }
    if value.is_empty() {
        return Ok(None);
    }
    if blank {
        if values.get(name).is_some_and(|v| v != "") {
            return Err(invalid());
        }
        if !blank_options(field).contains(&value) {
            return Err(invalid());
        }
        return Ok(Some(if value == "null" {
            Value::Null
        } else {
            json!("")
        }));
    }
    Ok(Some(match field.kind {
        Kind::Bool => match value {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" if field.nullable => Value::Null,
            _ => return Err(invalid()),
        },
        Kind::Float => crate::forms::float_input(field, value).map_err(|_| invalid())?,
        Kind::Revision => input::positive_int(value)?.into(),
        _ => value.into(),
    }))
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    fn controls(&self, admin: bool) -> Controls<'_, M> {
        let custom = self.admin.as_ref().filter(|_| admin).map(|a| &a.listing);
        let search = custom
            .filter(|c| !c.search.is_empty())
            .map_or(&self.listing.search, |c| &c.search);
        let filters = custom
            .filter(|c| !c.filters.is_empty())
            .map_or(&self.listing.filters, |c| &c.filters);
        let sortable = custom
            .filter(|c| !c.sortable.is_empty())
            .map_or(&self.listing.sortable, |c| &c.sortable);
        let related = if admin { self.references() } else { &[] };
        Controls {
            search,
            conditions: custom.map_or(&[], |settings| settings.conditions.as_slice()),
            filters,
            sortable,
            related,
            // Keep the compact search and yes/no form for existing sites.
            custom: custom.is_some_and(|c| !c.is_empty())
                || !related.is_empty()
                || search.len() > 1
                || filters.len() > 1
                || filters.iter().any(|f| f.kind != Kind::Bool || f.nullable)
                || !sortable.is_empty(),
        }
    }

    pub(super) fn filter_key(&self, field: &Field, admin: bool) -> &'static str {
        let key = match self.admin.as_ref() {
            Some(a) if admin && !a.listing.filters.is_empty() => {
                a.listing.filter_keys.get(field.name).copied()
            }
            _ => self.listing.filter_keys.get(field.name).copied(),
        };
        key.unwrap_or_else(|| self.rules.name(field))
    }

    pub(super) fn list_parameters(&self) -> Vec<Value> {
        let controls = self.controls(false);
        crate::spec::list_parameters(
            !controls.search.is_empty(),
            controls
                .filters
                .iter()
                .map(|&f| (self.filter_key(f, false), f, blank_options(f))),
            controls.sortable.iter().map(|&f| self.rules.name(f)),
        )
    }

    fn validate_list_keys(&self, admin: bool) -> Result<()> {
        let controls = self.controls(admin);
        let mut keys = BTreeSet::from(["page", "lang"]);
        if controls.searches() {
            keys.insert("q");
        }
        if controls.sorts() {
            keys.insert("sort");
        }
        if admin {
            keys.insert("result");
        }
        for reference in controls.related {
            let key = reference.path.via.name;
            if !keys.insert(key) || controls.sortable.iter().any(|f| self.rules.name(f) == key) {
                return Err(Error::Schema(format!(
                    "{}.{}: ambiguous staff label control",
                    self.name, key
                )));
            }
        }
        for condition in controls.conditions {
            let key = condition.key;
            if key.is_empty()
                || matches!(key, "q" | "sort")
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || !keys.insert(key)
            {
                return Err(Error::Schema(format!(
                    "{}: invalid or ambiguous condition key {key}",
                    self.name
                )));
            }
        }
        for &field in controls.filters {
            let key = self.filter_key(field, admin);
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || !keys.insert(key)
            {
                return Err(Error::Schema(format!(
                    "{}.{}: invalid or ambiguous query parameter {key}. Choose a distinct filter key",
                    self.name, field.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn validate_listing(&self) -> Result<()> {
        if self.pages.is_some() || self.api.is_some() {
            self.validate_list_keys(false)?;
        }
        if let Some(admin) = &self.admin {
            self.validate_list_keys(true)?;
            self.validate_controls(&admin.listing)?;
            let selected =
                |field: &&Field| admin.columns.is_empty() || admin.columns.contains(field);
            for field in self.controls(true).sortable {
                if !selected(field) {
                    return Err(Error::Schema(format!(
                        "{}.{}: sortable admin fields must be selected",
                        self.name, field.name
                    )));
                }
            }
            for condition in &admin.listing.conditions {
                if condition.label.trim().is_empty()
                    || condition.fields.is_empty()
                    || !condition
                        .fields
                        .iter()
                        .all(|f| selected(f) && self.list_scalar(f))
                {
                    return Err(Error::Schema(format!(
                        "{}.{}: admin conditions need a label and selected readable local scalar fields",
                        self.name, condition.key
                    )));
                }
            }
            for search in &admin.listing.search {
                if search.exact && !selected(&search.field) {
                    return Err(Error::Schema(format!(
                        "{}.{}: exact search needs a selected admin column",
                        self.name, search.field.name
                    )));
                }
            }
        }
        self.validate_controls(&self.listing)
    }

    pub(super) fn list_scalar(&self, field: &Field) -> bool {
        self.includes(field) && self.model_scalar(field)
    }

    pub(super) fn model_scalar(&self, field: &Field) -> bool {
        self.rules.options(field).readable(field)
            && M::field(field.name).is_ok_and(|f| f == field)
            && field.kind != Kind::Document
            && !self.is_nested(field)
            && !self.has_picker(field)
            && (field.related.is_empty() || field.related.contains(&"id"))
    }

    fn validate_controls(&self, settings: &Settings<M>) -> Result<()> {
        let invalid = |field: &Field, why: &str| {
            Error::Schema(format!("{}.{}: {why}", self.name, field.name))
        };
        let search = settings.search.iter().map(|s| s.field).collect::<Fields>();
        for fields in [&search, &settings.filters, &settings.sortable] {
            let mut seen = BTreeSet::new();
            for &field in fields {
                if !seen.insert(field.name) {
                    return Err(invalid(field, "duplicate list control"));
                }
                if matches!(field.kind, Kind::Pg(_)) {
                    return Err(invalid(
                        field,
                        "use a typed PostgreSQL predicate in a list view",
                    ));
                }
                if !self.list_scalar(field) {
                    return Err(invalid(field, "list controls require a readable scalar"));
                }
            }
        }
        for &field in &search {
            if field.kind != Kind::Text {
                return Err(invalid(field, "search requires text"));
            }
        }
        for &field in &settings.sortable {
            if self.rules.name(field).starts_with('-') {
                return Err(invalid(field, "ambiguous sort name"));
            }
        }
        Ok(())
    }

    // A repeated term never breaks a tie. No term after a unique primary
    // key can affect the ordering either. Diagnose both at the declaration.
    fn ineffective_order(order: &[Order<M>]) -> Option<&'static Field> {
        for (i, column) in order.iter().enumerate() {
            if order[..i].iter().any(|previous| {
                previous.field().kind.is_key() || previous.field().name == column.field().name
            }) {
                return Some(column.field());
            }
        }
        None
    }

    /// Apply an inherited order once at installation, before the same
    /// validation as an explicit resource order. Never let an unseen model
    /// sort key affect a narrower admin list or a row-masked response.
    pub(super) fn inherit_order(&mut self) -> Result<()> {
        if self.order.is_empty() {
            for &term in M::DEFAULT_ORDER {
                let field = term.field();
                if super::mask::affects::<M, Site>(field)
                    || self.admin.as_ref().is_some_and(|admin| {
                        admin.order.is_empty()
                            && !admin.columns.is_empty()
                            && !admin.columns.contains(&field)
                    })
                {
                    return Err(Error::Schema(format!(
                        "{}.{}: model ordering needs a visible list column. Set an explicit resource order",
                        self.name, field.name
                    )));
                }
            }
            self.order.extend_from_slice(M::DEFAULT_ORDER);
        }
        Ok(())
    }

    pub(super) fn list_size(&self, admin: bool) -> u32 {
        self.admin
            .as_ref()
            .filter(|_| admin)
            .and_then(|a| a.size)
            .unwrap_or(self.size)
    }

    pub(super) fn list_order(&self, admin: bool) -> &[Order<M>] {
        self.admin
            .as_ref()
            .filter(|a| admin && !a.order.is_empty())
            .map_or(&self.order, |a| &a.order)
    }

    pub(super) fn validate_order(&self) -> Result<()> {
        self.validate_list_order(&self.order, None)?;
        if let Some(editor) = &self.admin {
            self.validate_list_order(self.list_order(true), Some(editor))?;
        }
        Ok(())
    }

    fn validate_list_order(&self, order: &[Order<M>], editor: Option<&Admin<M>>) -> Result<()> {
        if let Some(field) = Self::ineffective_order(order) {
            return Err(Error::Schema(format!(
                "{}.{}: duplicate order column or term after primary key",
                self.name, field.name
            )));
        }
        for term in order {
            let field = term.field();
            if term.is_related() || !self.list_scalar(field) {
                return Err(Error::Schema(format!(
                    "{}.{}: list ordering requires a readable scalar",
                    self.name, field.name
                )));
            }
            // Staff links already identify each row by key. All other
            // registered sort terms must belong to the selected list.
            if super::mask::declared::<M, Site>(field)
                || !field.kind.is_key()
                    && editor.is_some_and(|admin| {
                        !admin.columns.is_empty() && !admin.columns.contains(&field)
                    })
            {
                return Err(Error::Schema(format!(
                    "{}.{}: default list ordering requires a visible column",
                    self.name, field.name
                )));
            }
        }
        Ok(())
    }

    /// Explicit resource defaults are inputs just like a requested sort.
    /// Declared masks were rejected at install. For an arbitrary callback,
    /// check every term on each row before slicing. Do not promote an
    /// internal fallback key to a caller-selected field.
    pub(super) fn default_order_inputs(&self, admin: bool, inputs: &mut Inputs<'_>) {
        if M::ROW_ACCESS.is_some() {
            inputs
                .required
                .extend(self.list_order(admin).iter().map(|term| term.field()));
        }
    }

    /// A caller's selection replaces the registered defaults. As with filters,
    /// callers must include selected columns in the per-row visibility check.
    pub(super) fn query_with_order(
        &self,
        actor: Option<&Actor>,
        order: &[Order<M>],
    ) -> Result<QuerySet<M>> {
        let order = if order.is_empty() {
            &self.order[..]
        } else {
            if Self::ineffective_order(order).is_some() {
                return Err(Error::Invalid(
                    "duplicate order column or term after primary key",
                ));
            }
            if !order
                .iter()
                .all(|term| !term.is_related() && self.list_scalar(term.field()))
            {
                return Err(Error::Forbidden);
            }
            order
        };
        let default;
        let order = if order.is_empty() {
            default = Order::new(M::field("id")?, true)?;
            std::slice::from_ref(&default)
        } else {
            order
        };
        self.ordered_query(actor, order)
    }

    // A record lookup must never evaluate a collection's default sort.
    // Preserve visibility, membership and explicit caller inputs.
    pub(super) fn key_query(&self, actor: Option<&Actor>) -> Result<QuerySet<M>> {
        self.ordered_query(actor, &[Order::new(M::field("id")?, false)?])
    }

    fn ordered_query(&self, actor: Option<&Actor>, order: &[Order<M>]) -> Result<QuerySet<M>> {
        let access = M::fields(actor);
        let query = QuerySet::new(self.visibility(actor)?);
        for &term in order {
            if term.is_related() || !access.permits(term.field()) {
                return Err(Error::Forbidden);
            }
        }
        query
            .order_by_expr(order)
            .for_organization(actor.and_then(Actor::selected_organization))
    }

    pub(super) fn filtered<'a>(
        &self,
        ctx: &'a Context,
        admin: bool,
    ) -> Result<(QuerySet<M>, Inputs<'a>)> {
        let criteria = self.criteria(&ctx.query, admin, Some(ctx))?;
        // Only the registered staff label selector can produce a related
        // order here. Regular resource queries still require local keys.
        let mut query = match criteria.order {
            Some(term) if term.is_related() => self.key_query(ctx.actor())?.order_by_expr(term),
            Some(_) => self.query_with_order(ctx.actor(), criteria.order.as_slice())?,
            None => self.query_with_order(ctx.actor(), self.list_order(admin))?,
        };
        for filter in criteria.filters {
            query = query.filter_expr(filter);
        }
        Ok((query, criteria.inputs))
    }

    // Links validate only the declared shape. Never consult a request's
    // scope, run a database query or grant access to the destination here.
    pub(super) fn check_list_link(&self, values: &input::Fields, admin: bool) -> Result<()> {
        input::page(values)?;
        self.criteria(values, admin, None)?;
        Ok(())
    }

    fn criteria<'a>(
        &self,
        values: &'a input::Fields,
        admin: bool,
        request: Option<&Context>,
    ) -> Result<Criteria<'a, M>> {
        let controls = self.controls(admin);
        let access = request.map_or_else(FieldAccess::schema, |ctx| M::fields(ctx.actor()));
        let mut filters = Vec::new();
        let mut inputs = Inputs::default();
        let mut order = None;
        if controls.sorts()
            && let Some(value) = values
                .get("sort")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        {
            let name = value.strip_prefix('-').unwrap_or(value);
            if let Some(reference) = controls.reference(name) {
                order = Some(reference.path.order(value.starts_with('-'))?);
            } else {
                let field = controls
                    .sortable
                    .iter()
                    .copied()
                    .find(|f| self.rules.name(f) == name)
                    .ok_or(Error::Invalid("unsupported sort column"))?;
                order = Some(Order::new(field, value.starts_with('-'))?);
                inputs.required.push(field);
            }
        }
        for (key, value) in values {
            let raw = value.as_str().ok_or(Error::Invalid("query value"))?;
            match key.as_str() {
                "page" => {}
                "result" if admin => {}
                "sort" if controls.sorts() => {}
                "q" if controls.searches() => {
                    let fields: Vec<_> = controls
                        .search
                        .iter()
                        .copied()
                        .filter(|s| s.allowed(request, &access))
                        .collect();
                    if fields.is_empty() && controls.related.is_empty() {
                        return Err(Error::Forbidden);
                    }
                    if !raw.is_empty() {
                        let mut terms = fields
                            .iter()
                            .map(|search| search.filter::<M, Site>(raw))
                            .chain(controls.related.iter().map(|r| r.path.search(raw)));
                        let mut predicate = terms.next().ok_or(Error::Forbidden)??;
                        for term in terms {
                            predicate = predicate.or(term?);
                        }
                        filters.push(predicate);
                        inputs.search = Some((raw, fields));
                    }
                }
                key => {
                    let blank = key.strip_suffix(":blank");
                    let name = blank.unwrap_or(key);
                    if let Some(reference) = controls.reference(name) {
                        let mut label = reference.path.label.clone();
                        label.nullable = reference.path.nullable();
                        if let Some(value) =
                            filter_value(values, &label, name, blank.is_some(), raw)?
                        {
                            filters.push(reference.path.exact(value)?);
                        }
                        continue;
                    }
                    if let Some(condition) = controls.conditions.iter().find(|c| c.key == key) {
                        if !condition.allowed(request, &access) {
                            return Err(Error::Forbidden);
                        }
                        if let Some(filter) = condition.selected(raw)? {
                            inputs.required.extend(condition.fields.iter().copied());
                            filters.push(filter);
                        }
                        continue;
                    }
                    let field = controls
                        .filters
                        .iter()
                        .copied()
                        .find(|f| self.filter_key(f, admin) == name)
                        .ok_or(Error::Invalid("unsupported list parameter"))?;
                    if !access.permits(field) {
                        return Err(Error::Forbidden);
                    }
                    if let Some(value) = filter_value(values, field, name, blank.is_some(), raw)? {
                        inputs.required.push(field);
                        // An empty blob is a byte literal. Only an empty
                        // stored string must bypass text normalization.
                        filters.push(
                            if field.kind == Kind::Text && blank.is_some() && value == "" {
                                Filter::exact_text(field, "")?
                            } else {
                                Filter::eq(field, value)?
                            },
                        );
                    }
                }
            }
        }
        if order.is_none() {
            self.default_order_inputs(admin, &mut inputs);
        }
        if let Some(guard) = super::mask::visibility::<M, Site>(&inputs.required) {
            filters.push(guard);
        }
        Ok(Criteria {
            order,
            filters,
            inputs,
        })
    }

    pub(super) fn present_listing(
        &self,
        ctx: &Context,
        admin: bool,
        layout: &mut Value,
    ) -> Option<&'static Field> {
        let controls = self.controls(admin);
        let access = M::fields(ctx.actor());
        let visible = |fields: &[&'static Field]| -> Fields {
            fields
                .iter()
                .copied()
                .filter(|field| access.permits(field))
                .collect()
        };
        let search = controls
            .search
            .iter()
            .filter(|s| s.allowed(Some(ctx), &access))
            .collect::<Vec<_>>();
        let filters = visible(controls.filters);
        let mut sortable = visible(controls.sortable);
        sortable.extend(controls.related.iter().map(|r| r.path.via));
        let flag = filters
            .iter()
            .copied()
            .find(|f| self.presentation.is_status(f))
            .or_else(|| filters.iter().copied().find(|f| f.kind == Kind::Bool));
        layout["searchable"] = (!search.is_empty() || !controls.related.is_empty()).into();
        layout["search_name"] = json!(
            search
                .first()
                .map(|s| self.rules.name(s.field))
                .or_else(|| controls.related.first().map(|r| r.path.via.name))
        );
        layout["filter_name"] = json!(flag.map(|f| self.rules.name(f)));
        layout["q"] = ctx.query.get("q").cloned().unwrap_or_default();
        if let Some(flag) = flag {
            let key = self.filter_key(flag, admin);
            layout["filter_key"] = key.into();
            layout["filter_value"] = ctx.query.get(key).cloned().unwrap_or_default();
        }
        ctx.list_language_links(layout, admin);
        if !controls.custom {
            return flag;
        }

        let descriptor = |field: &&Field| json!({"name":self.rules.name(field), "label":self.rules.label(field)});
        let mut filters = filters
            .iter()
            .map(|field| {
                let name = self.filter_key(field, admin);
                let mut description = descriptor(field);
                description["key"] = name.into();
                description["value"] = ctx.query.get(name).cloned().unwrap_or_default();
                description["nullable"] = field.nullable.into();
                description["kind"] = match field.kind {
                    Kind::Bool => "bool",
                    Kind::Text | Kind::Binary => "text",
                    Kind::Date => "date",
                    Kind::LocalTime => "time",
                    Kind::UtcDateTime => "instant",
                    Kind::Decimal { .. } | Kind::WideDecimal { .. } | Kind::Float => "decimal",
                    Kind::UuidKey | Kind::UuidRef => "uuid",
                    _ => "integer",
                }
                .into();
                if !blank_options(field).is_empty() {
                    let key = format!("{name}:blank");
                    description["blank"] = ctx.query.get(&key).cloned().unwrap_or_default();
                    description["blank_name"] = key.into();
                }
                description
            })
            .collect::<Vec<_>>();
        filters.extend(controls.conditions.iter().filter(|c| c.allowed(Some(ctx), &access)).map(|c| {
            json!({"name":c.key, "key":c.key, "label":c.label, "kind":"condition", "value":ctx.query.get(c.key)})
        }));
        filters.extend(controls.related.iter().map(|r| {
            let f = r.path.via;
            let key = format!("{}:blank", f.name);
            json!({
                "name": f.name, "key": f.name, "label": f.label,
                "kind": "text", "value": ctx.query.get(f.name),
                "nullable": r.path.nullable(), "blank_name":key, "blank":ctx.query.get(&key)
            })
        }));
        let sort = ctx.query.get("sort").and_then(Value::as_str).unwrap_or("");
        if let Some(columns) = layout["columns"].as_array_mut() {
            for column in columns {
                let Some(name) = column["name"].as_str() else {
                    continue;
                };
                if !sortable.iter().any(|f| self.rules.name(f) == name) {
                    continue;
                }
                let descending = format!("-{name}");
                let direction = if sort == name {
                    Some("ascending")
                } else if sort == descending {
                    Some("descending")
                } else {
                    None
                };
                let link = url(
                    ctx,
                    admin,
                    "sort",
                    if sort == name { &descending } else { name },
                );
                column["sort_url"] = link.into();
                column["direction"] = json!(direction);
            }
        }
        let active = ctx
            .query
            .iter()
            .any(|(key, value)| key != "page" && (!admin || key != "result") && value != "");
        layout["listing"] = json!({
            "action":ctx.path,
            "search":search.iter().map(|s| {
                let mut field = descriptor(&s.field);
                if s.exact { field["exact"] = true.into(); }
                field
            }).chain(controls.related.iter().map(|r| descriptor(&r.path.via))).collect::<Vec<_>>(),
            "filters":filters,
            "sortable":sortable.iter().map(descriptor).collect::<Vec<_>>(),
            "sort":sort, "active":active,
        });
        flag
    }
}

// A new order starts at the first page. Both links preserve the validated
// filters and drop the one-off bulk receipt.
pub(super) fn url(ctx: &Context, admin: bool, key: &str, value: &str) -> String {
    let pairs = ctx
        .query
        .iter()
        .filter(|(k, _)| {
            k.as_str() != key && k.as_str() != "page" && (!admin || k.as_str() != "result")
        })
        .map(|(k, v)| (k.as_str(), v.as_str().unwrap_or_default()))
        .chain([(key, value)]);
    format!("{}?{}", ctx.path, crate::web::encode(pairs))
}
