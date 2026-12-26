//! Query controls for generated lists. The admin can opt into a wider
//! selection without changing the public list or its OpenAPI contract.
use super::{
    Admin, Column, Context, Field, FieldAccess, Filter, Kind, Model, Order, Policy, Query, Resource,
};
use crate::{Error, Result, data::Ordered, input};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Fields = Vec<&'static Field>;

#[derive(Default)]
pub(super) struct Settings {
    search: Fields,
    filters: Fields,
    filter_keys: BTreeMap<&'static str, &'static str>,
    sortable: Fields,
}

impl<M> Admin<M> {
    /// Search the listed text columns with one literal substring, matching
    /// any readable value. The first declaration replaces the resource default.
    pub fn search(mut self, text: Column<M, impl Ordered<Bound = String>>) -> Self {
        self.listing.search.push(text.field());
        self
    }
    /// Add an equality filter using the field's public name. The first
    /// declaration replaces the resource's default boolean filter.
    pub fn filter<T>(mut self, column: Column<M, T>) -> Self {
        self.listing.filters.push(column.field());
        self
    }
    /// Add an equality filter using a query key independent of the column's
    /// name, label or JSON representation.
    pub fn filter_as<T>(mut self, column: Column<M, T>, key: &'static str) -> Self {
        let field = column.field();
        self.listing.filters.push(field);
        self.listing.filter_keys.insert(field.name, key);
        self
    }
    /// Allow `sort=name` or `sort=-name` on the admin list only.
    pub fn sortable<T>(mut self, column: Column<M, T>) -> Self {
        self.listing.sortable.push(column.field());
        self
    }
}

struct Controls<'a> {
    search: &'a [&'static Field],
    filters: &'a [&'static Field],
    sortable: &'a [&'static Field],
    custom: bool,
}

#[derive(Default)]
pub(super) struct Inputs<'a> {
    required: Fields,
    search: Option<(&'a str, Fields)>,
}

struct Criteria<'a, M> {
    order: Option<Order<M>>,
    filters: Vec<Filter<M>>,
    inputs: Inputs<'a>,
}

impl Inputs<'_> {
    pub(super) fn requiring(required: Fields) -> Self {
        Self {
            required,
            search: None,
        }
    }

    // The caller has already checked the actor's access to every input
    // (including sort and the actual search disjunction) before building SQL.
    pub(super) fn row_rule<M: Policy<Site>, Site>(&self) -> Option<super::RowAccess<M>> {
        if self.required.is_empty() && self.search.is_none() {
            None
        } else {
            M::ROW_ACCESS
        }
    }

    pub(super) fn permits<M: Model>(&self, row: &M, access: &FieldAccess<M>) -> bool {
        if !self.required.iter().all(|f| access.permits(f)) {
            return false;
        }
        let Some((needle, fields)) = &self.search else {
            return true;
        };
        // SQL already matched at least one column. If a row mask removed
        // any of them, require a match in a remaining public value. The SQL
        // contains predicate has the same literal, case-sensitive semantics.
        fields.iter().all(|f| access.permits(f))
            || fields.iter().any(|f| {
                access.permits(f)
                    && row
                        .value(f)
                        .as_str()
                        .is_some_and(|text| text.contains(*needle))
            })
    }
}

fn has_blank_option(field: &Field) -> bool {
    field.kind == Kind::Text || field.nullable && field.kind != Kind::Bool
}

fn filter_value(
    values: &input::Fields,
    field: &Field,
    name: &str,
    blank: bool,
    value: &str,
) -> Result<Option<Value>> {
    let invalid = || Error::Invalid("list filter");
    if blank && !has_blank_option(field) {
        return Err(invalid());
    }
    if value.is_empty() {
        return Ok(None);
    }
    if blank {
        if values.get(name).is_some_and(|v| v != "") {
            return Err(invalid());
        }
        return match value {
            "null" if field.nullable => Ok(Some(Value::Null)),
            "empty" if field.kind == Kind::Text => Ok(Some(json!(""))),
            _ => Err(invalid()),
        };
    }
    Ok(Some(match field.kind {
        Kind::Bool => match value {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" if field.nullable => Value::Null,
            _ => return Err(invalid()),
        },
        Kind::Revision => input::positive_int(value)?.into(),
        _ => value.into(),
    }))
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    fn controls(&self, admin: bool) -> Controls<'_> {
        let custom = self.admin.as_ref().filter(|_| admin).map(|a| &a.listing);
        Controls {
            search: custom
                .filter(|c| !c.search.is_empty())
                .map_or(self.search.as_slice(), |c| &c.search),
            filters: custom
                .filter(|c| !c.filters.is_empty())
                .map_or(self.flag.as_slice(), |c| &c.filters),
            sortable: custom.map(|c| c.sortable.as_slice()).unwrap_or_default(),
            custom: custom.is_some_and(|c| {
                !c.search.is_empty() || !c.filters.is_empty() || !c.sortable.is_empty()
            }),
        }
    }

    pub(super) fn filter_key(&self, field: &Field, admin: bool) -> &'static str {
        let key = match self.admin.as_ref() {
            Some(a) if admin && !a.listing.filters.is_empty() => {
                a.listing.filter_keys.get(field.name).copied()
            }
            _ => self.flag_key,
        };
        key.unwrap_or_else(|| self.rules.name(field))
    }

    pub(super) fn validate_list_keys(&self, admin: bool) -> Result<()> {
        let controls = self.controls(admin);
        let mut keys = BTreeSet::from(["page", "lang"]);
        if !controls.search.is_empty() {
            keys.insert("q");
        }
        if !controls.sortable.is_empty() {
            keys.insert("sort");
        }
        if admin {
            keys.insert("result");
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

    pub(super) fn validate_listing(&self, admin: &Admin<M>) -> Result<()> {
        let settings = &admin.listing;
        let invalid = |field: &Field, why: &str| {
            Error::Schema(format!("{}.{}: {why}", self.name, field.name))
        };
        for fields in [&settings.search, &settings.filters, &settings.sortable] {
            let mut seen = BTreeSet::new();
            for &field in fields {
                if !seen.insert(field.name) {
                    return Err(invalid(field, "duplicate admin list control"));
                }
                if !self.readable(field)
                    || M::field(field.name)? != field
                    || field.kind == Kind::Document
                    || self.is_nested(field)
                    || self.has_picker(field)
                    || !field.related.is_empty() && !field.related.contains(&"id")
                {
                    return Err(invalid(
                        field,
                        "admin list controls require a readable scalar",
                    ));
                }
            }
        }
        for &field in &settings.search {
            if field.kind != Kind::Text {
                return Err(invalid(field, "search requires text"));
            }
        }
        self.validate_list_keys(true)?;
        for &field in &settings.sortable {
            if self.rules.name(field).starts_with('-') {
                return Err(invalid(field, "ambiguous admin sort name"));
            }
        }
        Ok(())
    }

    pub(super) fn filtered<'a>(
        &self,
        ctx: &'a Context,
        admin: bool,
    ) -> Result<(Query<M>, Inputs<'a>)> {
        let criteria = self.criteria(&ctx.query, admin, &M::fields(ctx.actor()))?;
        let mut query = self.ordered_query(ctx.actor(), criteria.order)?;
        for filter in criteria.filters {
            query = query.filter(filter);
        }
        Ok((query, criteria.inputs))
    }

    // Links validate only the declared shape. Never consult a request's
    // scope, run a database query or grant access to the destination here.
    pub(super) fn check_list_link(&self, values: &input::Fields, admin: bool) -> Result<()> {
        input::page(values)?;
        self.criteria(values, admin, &FieldAccess::schema())?;
        Ok(())
    }

    fn criteria<'a>(
        &self,
        values: &'a input::Fields,
        admin: bool,
        access: &FieldAccess<M>,
    ) -> Result<Criteria<'a, M>> {
        let controls = self.controls(admin);
        let mut filters = Vec::new();
        let mut inputs = Inputs::default();
        let mut order = self.order;
        if !controls.sortable.is_empty()
            && let Some(value) = values
                .get("sort")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        {
            let name = value.strip_prefix('-').unwrap_or(value);
            let field = controls
                .sortable
                .iter()
                .copied()
                .find(|f| self.rules.name(f) == name)
                .ok_or(Error::Invalid("unsupported sort column"))?;
            order = Some(Order::new(field, value.starts_with('-'))?);
            inputs.required.push(field);
        }
        for (key, value) in values {
            let raw = value.as_str().ok_or(Error::Invalid("query value"))?;
            match key.as_str() {
                "page" => {}
                "result" if admin => {}
                "sort" if !controls.sortable.is_empty() => {}
                "q" if !controls.search.is_empty() => {
                    let fields: Fields = controls
                        .search
                        .iter()
                        .copied()
                        .filter(|f| access.permits(f))
                        .collect();
                    if fields.is_empty() {
                        return Err(Error::Forbidden);
                    }
                    if !raw.is_empty() {
                        let mut predicate = Filter::contains(fields[0], raw)?;
                        for &field in &fields[1..] {
                            predicate = predicate.or(Filter::contains(field, raw)?);
                        }
                        filters.push(predicate);
                        inputs.search = Some((raw, fields));
                    }
                }
                key => {
                    let blank = key.strip_suffix(":blank");
                    let name = blank.unwrap_or(key);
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
                        filters.push(Filter::eq(field, value)?);
                    }
                }
            }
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
        let search = visible(controls.search);
        let filters = visible(controls.filters);
        let sortable = visible(controls.sortable);
        let flag = filters
            .iter()
            .copied()
            .find(|f| f.kind == Kind::Bool && f.name == "published")
            .or_else(|| filters.iter().copied().find(|f| f.kind == Kind::Bool));
        layout["searchable"] = (!search.is_empty()).into();
        layout["search_name"] = json!(search.first().map(|f| self.rules.name(f)));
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
        let filters = filters
            .iter()
            .map(|field| {
                let name = self.filter_key(field, admin);
                let mut description = descriptor(field);
                description["key"] = name.into();
                description["value"] = ctx.query.get(name).cloned().unwrap_or_default();
                description["nullable"] = field.nullable.into();
                description["kind"] = match field.kind {
                    Kind::Bool => "bool",
                    Kind::Text => "text",
                    Kind::Date => "date",
                    Kind::LocalTime => "time",
                    Kind::UtcDateTime => "instant",
                    Kind::Decimal { .. } => "decimal",
                    Kind::UuidKey | Kind::UuidRef => "uuid",
                    _ => "integer",
                }
                .into();
                if has_blank_option(field) {
                    let key = format!("{name}:blank");
                    description["blank"] = ctx.query.get(&key).cloned().unwrap_or_default();
                    description["blank_name"] = key.into();
                }
                description
            })
            .collect::<Vec<_>>();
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
            .any(|(key, value)| !matches!(key.as_str(), "page" | "result") && value != "");
        layout["listing"] = json!({
            "search":search.iter().map(descriptor).collect::<Vec<_>>(),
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
