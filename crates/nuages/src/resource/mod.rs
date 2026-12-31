//! One registered resource owns the model policy, allowed inputs and routes.
//! The model and the app do not depend on a particular HTTP or SQL backend.
pub(crate) mod access;
mod actions;
mod functions;
pub use functions::{AdminAction, AdminResult, AdminSelection};
mod admin_fields;
pub use admin_fields::AdminFields;
mod admin_page;
pub(crate) mod bind;
mod command;
mod computed;
pub use computed::DisplayInputs;
#[cfg(feature = "images")]
mod covers;
#[cfg(feature = "files")]
mod files;
mod http;
mod inline;
pub use inline::ChildWrites;
mod list_edit;
mod listing;
mod mask;
pub use mask::FieldMask;
mod nested;
mod operation_ids;
mod organization;
mod permission;
mod responses;
pub use permission::Permission;
mod picker;
pub use picker::RelationView;
mod presentation;
pub use presentation::Editorial;
mod read;
mod report;
pub use report::{RelatedCount, ResourceHandle, ResourceQuery};
mod scope;
pub use scope::{PageRequest, ReadRange, ReadScope};
mod tasks;
mod write_view;
pub use write_view::{Saved, WriteView};
mod schema;
pub(crate) mod site;
mod standalone;
pub(crate) use schema::Rules;
pub use schema::{FieldOptions, Schema};
pub use standalone::{AdminRegistration, AdminSite};

use std::{collections::BTreeSet, marker::PhantomData, sync::Arc};

use crate::{
    Error, Result,
    app::Registry,
    auth::Actor,
    data::{Assignment, Column, Field, Filter, Kind, Model, Order, QuerySet, ReadSchema},
    web::Context,
};

pub use read::Objects;

// Render the document text in both read views and edit controls. The API
// envelope stays on the wire. Only a genuine SQL NULL appears empty.
fn html_value(field: &Field, value: serde_json::Value) -> serde_json::Value {
    // Option values in HTML are strings, including negative numbers and zero.
    if field.numeric_integer && value.is_number() {
        return serde_json::Value::String(value.to_string());
    }
    if matches!(field.kind, Kind::Pg(_)) && !value.is_null() {
        return serde_json::Value::String(value.to_string());
    }
    if field.kind != Kind::Document || (field.nullable && value.is_null()) {
        return value;
    }
    let document = if field.nullable {
        &value["value"]
    } else {
        &value
    };
    serde_json::Value::String(document.to_string())
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Action {
    Edit,
    Delete,
    Named(&'static str),
}

impl Action {
    pub const fn named(name: &'static str) -> Self {
        Self::Named(name)
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Delete => "delete",
            Self::Named(name) => name,
        }
    }
}

pub struct FieldAccess<M> {
    hidden: BTreeSet<&'static str>,
    no_create: BTreeSet<&'static str>,
    no_update: BTreeSet<&'static str>,
    no_aggregate: BTreeSet<&'static str>,
    marker: PhantomData<fn() -> M>,
}

impl<M> FieldAccess<M> {
    pub fn schema() -> Self {
        Self {
            hidden: BTreeSet::new(),
            no_create: BTreeSet::new(),
            no_update: BTreeSet::new(),
            no_aggregate: BTreeSet::new(),
            marker: PhantomData,
        }
    }
    /// Omit a field from responses and refuse both input operations.
    pub fn hide<T>(&mut self, column: Column<M, T>) {
        self.hidden.insert(column.field().name);
    }

    /// Refuse a supplied create value without hiding the stored result.
    pub fn deny_create<T>(&mut self, column: Column<M, T>) {
        self.no_create.insert(column.field().name);
    }
    /// Disallow this visible field as a report group key, metric input
    /// or metric condition. Use [Self::hide] to prohibit reading or
    /// filtering on the value itself, including ordinary counts.
    pub fn deny_aggregate<T>(&mut self, column: Column<M, T>) {
        self.no_aggregate.insert(column.field().name);
    }

    /// Keep a visible value while refusing changes to it.
    pub fn deny_update<T>(&mut self, column: Column<M, T>) {
        self.no_update.insert(column.field().name);
    }
    /// Preserve visibility and reject both kinds of client assignments.
    pub fn read_only<T>(&mut self, column: Column<M, T>) {
        self.deny_create(column);
        self.deny_update(column);
    }

    // The callback may replace its entire mask. Merge the actor's
    // restrictions afterwards, so a row can never restore a hidden field.
    fn with_row(&self, row: &M, actor: Option<&Actor>, rule: RowAccess<M>) -> Self {
        let mut fields = Self::schema();
        rule(row, actor, &mut fields);
        fields.hidden.extend(&self.hidden);
        fields.no_create.extend(&self.no_create);
        fields.no_update.extend(&self.no_update);
        fields.no_aggregate.extend(&self.no_aggregate);
        fields
    }

    fn permits_input(&self, field: &Field, create: bool) -> bool {
        let denied = if create {
            &self.no_create
        } else {
            &self.no_update
        };
        self.permits(field) && !denied.contains(field.name)
    }

    pub(crate) fn permits(&self, field: &Field) -> bool {
        !self.hidden.contains(field.name)
    }
}

/// Additional restrictions for one record. The callback receives a fresh
/// mask. Its decisions can only narrow the actor's field access.
pub type RowAccess<M> = fn(&M, Option<&Actor>, &mut FieldAccess<M>);

/// Use the built-in staff permissions or supply your own scope and actions.
/// The default denies access. Staff status alone grants nothing.
///
/// A project can implement `Policy<MySite>` for a model from another crate
/// by declaring its own marker type `MySite`. Mount that model with
/// `Resource::<ModelType, MySite>::new()`. Every resource for the same model
/// in one app must select the same policy. The marker holds no runtime data.
pub trait Policy<Site = ()>: Model {
    /// Opt into model-level view, add, change and delete permissions,
    /// transactional change logs and per-record admin history. A resource
    /// still has to be mounted. Override individual methods for app rules.
    const STAFF_PERMISSIONS: bool = false;

    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if Self::STAFF_PERMISSIONS && actor.is_some_and(|a| a.can_model::<Self>(Permission::View)) {
            Filter::all()
        } else {
            Filter::none()
        }
    }
    /// Request-level restrictions. The result can be shared across a page.
    fn fields(_actor: Option<&Actor>) -> FieldAccess<Self> {
        FieldAccess::schema()
    }

    /// Use a full mask for record-dependent write restrictions or rules
    /// that may change arbitrary fields. Keep it free of side effects.
    /// Writes recheck under lock. This rule may affect every list input.
    const ROW_ACCESS: Option<RowAccess<Self>> = None;

    /// Use `Self::NOTE.hide_when(Self::CLOSED)` for a local boolean or
    /// [Column::hide_if] for arbitrary Rust logic. The former can participate
    /// in SQL filters and searches. When [Self::ROW_ACCESS] is also set,
    /// its conservative input checks remain in force.
    const FIELD_MASKS: &'static [FieldMask<Self>] = &[];

    fn can_create(actor: &Actor) -> bool {
        Self::STAFF_PERMISSIONS && actor.can_model::<Self>(Permission::Add)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        Self::STAFF_PERMISSIONS
            && match action {
                Action::Edit => actor.can_model::<Self>(Permission::Change),
                Action::Delete => actor.can_model::<Self>(Permission::Delete),
                Action::Named(_) => false,
            }
    }
    fn can_admin(actor: &Actor) -> bool {
        Self::STAFF_PERMISSIONS && actor.can_model::<Self>(Permission::View)
    }
    /// Grant access to the history of this visible row.
    fn can_view_history(&self, actor: &Actor) -> bool {
        Self::STAFF_PERMISSIONS && actor.can_model::<Self>(Permission::View)
    }
    /// Additional ceiling on every admin mutation. Staff status, can_admin
    /// and the normal model action policy are still required.
    fn can_manage(_actor: &Actor) -> bool {
        true
    }
}

pub struct Admin<M> {
    group: Option<&'static str>,
    base: String,
    base_from_name: bool,
    order: Vec<Order<M>>,
    size: Option<u32>,
    label: Option<&'static str>,
    read_only: bool,
    detail: &'static str,
    history: bool,
    history_names: bool,
    list: &'static str,
    columns: Vec<&'static Field>,
    computed: Vec<computed::ComputedText<M>>,
    list_edit: Vec<&'static Field>,
    form_layouts: admin_fields::Layouts<M>,
    inline_plans: Vec<inline::Plan>,
    listing: listing::Settings<M>,
    pickers: Vec<picker::Picker>,
    actions: Vec<Action>,
    bulk: Vec<actions::Batch>,
    callbacks: Vec<functions::Callback>,
    labels: Vec<(Action, &'static str)>,
    _model: PhantomData<fn() -> M>,
}

/// Inherit the directory for this scope, falling back to `/admin/<name>/`.
/// Use [Admin::at] for an explicit path.
impl<M> Default for Admin<M> {
    fn default() -> Self {
        Self {
            group: None,
            base: String::new(),
            base_from_name: true,
            order: Vec::new(),
            size: None,
            label: None,
            read_only: false,
            detail: "admin_detail.html",
            history: false,
            history_names: false,
            list: "admin.html",
            columns: vec![],
            computed: vec![],
            list_edit: vec![],
            form_layouts: Default::default(),
            inline_plans: vec![],
            listing: listing::Settings::default(),
            pickers: vec![],
            actions: vec![],
            bulk: vec![],
            callbacks: vec![],
            labels: vec![],
            _model: PhantomData,
        }
    }
}

impl<M> Admin<M> {
    pub fn at(base: &str) -> Self {
        Self {
            base: base.to_owned(),
            base_from_name: false,
            ..Self::default()
        }
    }
    /// Title for this admin list and its inline section. A labeled child
    /// also gets an authorized list link from the parent admin.
    pub fn label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }
    /// Install only the list and individual read pages on this admin.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    /// Register a metadata-only history, independently authorized per row.
    pub fn history(mut self) -> Self {
        self.history = true;
        self
    }
    /// Also show the operator's current public username to authorized history
    /// readers. The audit log itself retains the account identifier only.
    pub fn history_with_names(mut self) -> Self {
        self.history_names = true;
        self.history()
    }

    pub fn list_template(mut self, name: &'static str) -> Self {
        self.list = name;
        self
    }
    pub fn detail_template(mut self, name: &'static str) -> Self {
        self.detail = name;
        self
    }
    pub fn column<T>(mut self, f: Column<M, T>) -> Self {
        self.columns.push(f.field());
        self
    }
    pub fn action(mut self, a: Action) -> Self {
        self.actions.push(a);
        self
    }
    /// Label a single and/or batch transition by identity, independent of
    /// registration order. This does not register or grant the action.
    pub fn action_label_for(mut self, action: Action, label: &'static str) -> Self {
        self.labels.push((action, label));
        self
    }
    pub fn bulk_action(mut self, a: Action) -> Self {
        self.bulk.push(actions::Batch {
            action: a,
            atomic: false,
        });
        self
    }
    /// Apply a selection as a single unit. A failed record cancels all
    /// writes, audits and notifications in this selection.
    pub fn atomic_bulk_action(mut self, action: Action) -> Self {
        self.bulk.push(actions::Batch {
            action,
            atomic: true,
        });
        self
    }
}

type Scope<M> = fn(Option<&Actor>) -> Filter<M>;
type Transition<M> = fn(&M) -> Result<Vec<Assignment<M>>>;

struct Operation<M> {
    action: Action,
    slug: &'static str,
    apply: Transition<M>,
}

/// A mounted model and its public views. With no explicit sort, lists use
/// descending primary keys. Explicit orders use ascending keys to break ties
/// unless the order already contains a key.
pub struct Resource<M, Site = ()> {
    _site: PhantomData<fn() -> Site>,
    name: &'static str,
    operation_ids: operation_ids::Ids,
    pages: Option<String>,
    pages_from_name: bool,
    api: Option<String>,
    api_from_name: bool,
    audit: bool,
    standalone: Option<standalone::Owner>,
    admin: Option<Admin<M>>,
    pickers: Vec<picker::Picker>,
    child_plans: Vec<inline::Plan>,
    children: Vec<Box<dyn inline::Group>>,
    child_only: bool,
    listing: listing::Settings<M>,
    order: Vec<Order<M>>,
    size: u32,
    transitions: Vec<Operation<M>>,
    notify: Vec<Action>,
    tasks: Vec<(Action, crate::tasks::TaskKey)>,
    projection: Option<&'static [&'static str]>,
    responses: responses::Responses,
    nested: Vec<nested::Nested>,
    rules: Arc<Rules>,
    writers: write_view::Writers<M>,
    organization: Option<Box<dyn organization::Organization>>,
    restrictions: Vec<Scope<M>>,
    views: Vec<crate::Route<ListView<M, Site>>>,
    admin_pages: Vec<admin_page::Page<M, Site>>,
    read_only: bool,
    detail: &'static str,
    presentation: presentation::Layout<M>,
    #[cfg(feature = "images")]
    image: Option<crate::ImageOptions>,
    #[cfg(feature = "files")]
    attachments: Vec<crate::Attachment<M>>,
}

impl<M: Policy<Site>, Site: 'static> Default for Resource<M, Site> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub fn new() -> Self {
        Self {
            _site: PhantomData,
            name: M::NAME,
            operation_ids: Default::default(),
            pages: None,
            pages_from_name: false,
            api: None,
            api_from_name: false,
            audit: false,
            standalone: None,
            admin: None,
            pickers: vec![],
            child_plans: vec![],
            children: vec![],
            child_only: false,
            listing: listing::Settings::default(),
            order: Vec::new(),
            size: 20,
            transitions: vec![],
            notify: vec![],
            tasks: vec![],
            projection: None,
            responses: responses::Responses::default(),
            nested: Vec::new(),
            rules: Arc::default(),
            writers: write_view::Writers::default(),
            organization: None,
            restrictions: Vec::new(),
            views: vec![],
            admin_pages: vec![],
            read_only: M::READ_ALL,
            detail: "detail.html",
            presentation: presentation::Layout::Fields,
            #[cfg(feature = "images")]
            image: None,
            #[cfg(feature = "files")]
            attachments: vec![],
        }
    }

    /// Dotted names qualify each generated route, e.g. `catalog.items_list`.
    /// Mount a separate resource for each API version.
    pub fn name(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }
    /// Serve HTML at `/<name>/`. The last part of the final dotted
    /// resource name is used as written, with no pluralization.
    pub fn default_pages(mut self) -> Self {
        self.pages_from_name = true;
        self.pages = None;
        self
    }
    /// Serve JSON at `/api/<name>/`. Like [Self::default_pages], this
    /// uses the final resource name. Explicit [Self::api] and this
    /// setting replace each other. Use `api` for organization paths.
    pub fn default_api(mut self) -> Self {
        self.api_from_name = true;
        self.api = None;
        self
    }
    /// Serve the default staff UI at `<admin_site>/<name>/`. To customize
    /// that UI, use `.admin(Admin::default().label("Books"))`.
    pub fn default_admin(self) -> Self {
        self.admin(Admin::default())
    }
    /// Set or replace the HTML base path.
    pub fn pages(mut self, base: &str) -> Self {
        self.pages_from_name = false;
        self.pages = Some(base.to_owned());
        self
    }
    /// Set or replace the JSON base path. This does not add another mount.
    pub fn api(mut self, base: &str) -> Self {
        self.api_from_name = false;
        self.api = Some(base.to_owned());
        self
    }
    /// Set or replace the admin configuration.
    pub fn admin(mut self, mut admin: Admin<M>) -> Self {
        admin.history |= M::STAFF_PERMISSIONS;
        self.admin = Some(admin);
        self
    }

    crate::data::order_methods!(Order<M>);
    crate::data::sort_selectors!(pub for M => Self);

    /// Mount a read-only service handler with the current resource's policy
    /// and projection. The view can narrow the scope, never replace it.
    pub fn view(mut self, route: crate::Route<ListView<M, Site>>) -> Self {
        self.views.push(route);
        self
    }
    pub fn page_size(mut self, size: u32) -> Self {
        self.size = size;
        self
    }
    pub fn detail_template(mut self, name: &'static str) -> Self {
        self.detail = name;
        self
    }
    /// Select a named response projection and disable writes on this mount.
    /// The policy and per-field restrictions still apply to the selected fields.
    #[must_use]
    pub fn read_as<S: ReadSchema<M>>(mut self) -> Self {
        self.projection = Some(S::FIELDS);
        self.read_only = true;
        self
    }
    /// Intersect the policy scope and every earlier restriction with this one.
    pub fn narrow(mut self, predicate: fn(Option<&Actor>) -> Filter<M>) -> Self {
        self.restrictions.push(predicate);
        self
    }
    fn readable(&self, f: &Field) -> bool {
        self.includes(f) && self.rules.options(f).readable(f)
    }
    fn includes(&self, field: &Field) -> bool {
        self.projection.is_none_or(|s| s.contains(&field.name))
    }
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    /// Include changes made through this resource in the transactional
    /// change log. Other surfaces and direct ORM operations are unaffected.
    /// Required model auditing and staff permissions are always honored.
    pub fn audit(mut self) -> Self {
        self.audit = true;
        self
    }
    pub fn action(mut self, action: Action, slug: &'static str, apply: Transition<M>) -> Self {
        self.transitions.push(Operation {
            action,
            slug,
            apply,
        });
        self
    }
    pub fn notify(mut self, action: Action) -> Self {
        self.notify.push(action);
        self
    }
    #[cfg(feature = "images")]
    pub fn cover(mut self, options: crate::ImageOptions) -> Self {
        self.image = Some(options);
        self
    }

    fn has_cover(&self) -> bool {
        #[cfg(feature = "images")]
        {
            self.image.is_some()
        }
        #[cfg(not(feature = "images"))]
        {
            false
        }
    }

    fn revision() -> Option<&'static Field> {
        M::FIELDS.iter().find(|f| f.kind == Kind::Revision)
    }

    // A URL or submitted selection identifies its owner even when a
    // restricted projection omits the key from the visible table columns.
    fn visible_identity(&self, access: &FieldAccess<M>) -> bool {
        let visible = |field: &Field| self.readable(field) && access.permits(field);
        M::field("id").is_ok_and(visible) && Self::revision().is_none_or(visible)
    }

    #[cfg(any(feature = "images", feature = "files"))]
    fn media_revision(&self, row: &M, actor: Option<&Actor>) -> Result<crate::data::Revision> {
        if !self.visible_identity(&Self::access(actor, Some(row))) {
            return Err(Error::NotFound);
        }
        row.revision().ok_or(Error::Internal)
    }

    #[cfg(any(feature = "images", feature = "files"))]
    fn hidden_media_reply(&self, ctx: &Context, admin: bool) -> Result<crate::Response> {
        if ctx.form {
            let area = if admin { "admin" } else { "page" };
            crate::Response::redirect(&self.link(ctx, area, "list", None)?)
        } else {
            Ok(crate::Response::empty())
        }
    }

    fn audited(&self) -> bool {
        self.audit || M::AUDIT_REQUIRED || M::STAFF_PERMISSIONS
    }

    fn admin_allows(&self, actor: Option<&Actor>) -> bool {
        self.admin.is_some()
            && actor.is_some_and(|a| {
                a.is_staff()
                    && M::can_admin(a)
                    && self
                        .references()
                        .iter()
                        .all(|reference| (reference.allowed)(a))
            })
    }

    fn admin_writable(&self) -> bool {
        !self.read_only && self.admin.as_ref().is_some_and(|a| !a.read_only)
    }
    fn manages(&self, actor: Option<&Actor>) -> bool {
        self.admin_writable() && self.admin_allows(actor) && actor.is_some_and(M::can_manage)
    }

    fn can_create(&self, actor: Option<&Actor>) -> bool {
        !self.read_only
            && actor.is_some_and(M::can_create)
            && (self.standalone.is_none()
                || M::FIELDS.iter().all(|f| {
                    f.kind.is_key()
                        || f.kind == Kind::Revision
                        || f.from_actor
                        || !f.required_on_create()
                        || self.rules.options(f).writable(f, true)
                }))
    }

    fn access(actor: Option<&Actor>, row: Option<&M>) -> FieldAccess<M> {
        let fields = M::fields(actor);
        match (row, mask::rule::<M, Site>()) {
            (Some(row), Some(rule)) => fields.with_row(row, actor, rule),
            _ => fields,
        }
    }

    fn visibility(&self, actor: Option<&Actor>) -> Result<Filter<M>> {
        self.restrictions
            .iter()
            .fold(M::scope(actor), |scope, predicate| {
                scope.and(predicate(actor))
            })
            .resource_scope()
    }

    fn query(&self, actor: Option<&Actor>) -> Result<QuerySet<M>> {
        self.query_with_order(actor, &[])
    }

    fn validate(&self, embedded: bool) -> Result<()> {
        let fail = |reason: &str| Error::Schema(format!("{}: {reason}", self.name));
        self.validate_actions()?;
        self.validate_callbacks()?;
        mask::validate::<M, Site>()?;
        #[cfg(feature = "files")]
        if embedded && !self.attachments.is_empty() {
            return Err(fail("nested projections cannot register file attachments"));
        }
        if !operation_ids::valid_name(self.name) {
            return Err(fail(
                "invalid resource name: use nonempty dot-separated parts containing ASCII letters, digits, '_' or '-'",
            ));
        }
        self.validate_schema()?;
        self.validate_responses()?;
        self.validate_order()?;
        self.writers.validate(self.name, self.read_only)?;
        self.validate_presentation()?;
        self.validate_admin_pages()?;
        self.validate_listing()?;
        if let Some(admin) = &self.admin {
            if admin.label.is_some_and(|s| s.trim().is_empty()) {
                return Err(fail("admin labels need visible text"));
            }
            if admin.history && !self.audited() {
                return Err(fail("admin history requires an audited model"));
            }
            if !self.admin_writable() && (!admin.actions.is_empty() || !admin.bulk.is_empty()) {
                return Err(fail("read-only admin cannot declare actions"));
            }
            self.validate_list_edit(admin)?;
            self.validate_form_sections(admin)?;
            if !admin.bulk.is_empty() && Self::revision().is_none() {
                return Err(fail("bulk changes require a revision"));
            }
            let mut unique = BTreeSet::new();
            if let Some(field) = admin.columns.iter().find(|f| !unique.insert(f.name)) {
                return Err(fail(&format!("duplicate admin column {}", field.name)));
            }
        }
        if self.size == 0 || self.admin.as_ref().is_some_and(|a| a.size == Some(0)) {
            return Err(fail("page size must be positive"));
        }
        // A read-only projection can expose just its named views. Do not
        // require an extra generated collection or detail route for it.
        if embedded {
            if self.projection.is_none()
                || !self.child_plans.is_empty()
                || self.has_collection()
                || self.operation_ids.configured()
                || !self.views.is_empty()
                || !self.listing.is_empty()
                || !self.order.is_empty()
            {
                return Err(fail(
                    "nested reads require an explicit schema and no routes or list settings",
                ));
            }
        } else if !self.child_only && !self.has_collection() {
            if self.views.is_empty() {
                return Err(fail("register a page, API, admin path or read-only view"));
            }
            if !self.read_only {
                return Err(fail(
                    "select read_only or a read schema for a view-only resource",
                ));
            }
        }
        if let Some(selected) = self.projection {
            let mut seen = BTreeSet::new();
            if selected.is_empty()
                || selected
                    .iter()
                    .any(|n| !seen.insert(n) || !M::field(n).is_ok_and(|f| f.readable))
            {
                return Err(fail("projection must select unique, readable model fields"));
            }
        }
        if !embedded
            && (!M::field("id")?.readable
                || !self.includes(M::field("id")?)
                || (!self.read_only && Self::revision().is_some_and(|f| !f.readable)))
        {
            return Err(fail("the HTTP schema must include id and any revision"));
        }
        if self.read_only && (!self.transitions.is_empty() || self.has_cover()) {
            return Err(fail("read-only resource cannot declare write operations"));
        }
        if (self.has_cover()
            || !self.notify.is_empty()
            || !self.tasks.is_empty()
            || self.writers.notifications())
            && Self::revision().is_none()
        {
            return Err(fail("covers and event delivery require a revision"));
        }
        for base in self
            .pages
            .iter()
            .chain(self.api.iter())
            .chain(self.admin.iter().map(|a| &a.base))
        {
            let organization = self.organization_kind();
            if !crate::web::Endpoint::valid_resource_base(base, organization) {
                if organization.is_some() {
                    return Err(fail(&format!(
                        "invalid base path {base}: include exactly one complete {{org}} segment"
                    )));
                }
                return Err(fail(&format!("invalid base path {base}")));
            }
        }
        for f in M::FIELDS {
            if f.related.iter().any(|s| !["id", "username"].contains(s)) {
                return Err(fail("only public account fields may be projected"));
            }
        }
        for &f in self.admin.iter().flat_map(|a| &a.columns) {
            if !self.readable(f) || M::field(f.name)? != f {
                return Err(fail(&format!("{} is not a readable column", f.name)));
            }
        }
        Ok(())
    }

    fn register_models(
        &self,
        registry: &mut Registry,
        embedded: bool,
        parent: Option<&'static str>,
    ) -> Result<()> {
        self.validate(embedded)?;
        // Deleting an attachment owner must retire its data in the same
        // transaction. Direct storage deletes cannot execute resource hooks.
        #[cfg(feature = "files")]
        if registry.independent && !self.attachments.is_empty() {
            return Err(Error::Schema(
                "attachment owners require App::mount for transactional cleanup".into(),
            ));
        }
        if registry.independent && self.has_cover() {
            return Err(Error::Schema(
                "cover owners require App::mount for transactional cleanup".into(),
            ));
        }
        if let Some(owner) = &self.standalone {
            (owner.register)(registry)?;
        } else {
            registry.mount::<M, Site>()?;
        }
        registry.resource_audit |= self.audited() || self.writes_from_actions();
        let root = self.register_organization(registry, embedded, parent)?;
        if M::FIELDS
            .iter()
            .any(|f| f.from_actor || !f.related.is_empty())
        {
            registry.requires_accounts = true;
        }
        self.register_pickers(registry, root)?;
        self.register_nested(registry, root)
    }

    // A handler-only view may impose additional rules. Never expose it as
    // an independent transaction report, even in offline operator guidance.
    fn has_collection(&self) -> bool {
        self.api_from_name
            || self.pages_from_name
            || self.api.is_some()
            || self.pages.is_some()
            || self.admin.is_some()
    }

    pub(crate) fn install(self, registry: &mut Registry) -> Result<()> {
        self.install_shared(registry).map(|_| ())
    }

    fn install_shared(mut self, registry: &mut Registry) -> Result<Arc<Self>> {
        // Resolve once, before the same validation and route generation
        // used for explicit paths. Child mounts also pass through here.
        let name = self.prefix();
        if self.pages_from_name {
            self.pages = Some(format!("/{name}/"));
        }
        if self.api_from_name {
            self.api = Some(format!("/api/{name}/"));
        }
        if let Some(admin) = &mut self.admin
            && admin.base_from_name
        {
            let base = registry.sites.base::<M>()?;
            admin.base = if self.standalone.is_some() {
                format!("{base}{}/", M::NAME.replace('.', "/").to_ascii_lowercase())
            } else {
                format!("{base}{name}/")
            };
        }
        if let Some(admin) = &self.admin {
            for callback in &admin.callbacks {
                if let Some(form) = &callback.form {
                    registry.detail_templates.extend(form.templates());
                }
                if let Some(task) = callback.task {
                    self.tasks.push((Action::named(callback.slug), task));
                }
            }
        }
        self.inherit_order()?;
        self.register_models(registry, false, None)?;
        // Choose the first application page before installing a nested
        // child's routes. A global login cannot select an organization.
        if self.organization.is_none()
            && let Some(base) = &self.pages
        {
            registry.home.get_or_insert_with(|| base.clone());
        }
        self.mount_inlines(registry)?;
        if self.pages.is_some() || self.admin.is_some() || self.child_only {
            registry
                .detail_templates
                .extend(self.rules.widget_templates());
        }
        if self.pages.is_some() {
            registry.detail_templates.insert(self.detail);
        }
        if let Some(admin) = &self.admin {
            registry.detail_templates.extend([admin.list, admin.detail]);
        }
        registry.jobs |= !self.notify.is_empty() || self.writers.notifications();
        #[cfg(feature = "images")]
        if let Some(options) = &self.image {
            options.validate()?;
            registry.image_options.insert(self.name, options.clone());
        }
        if registry.access.resources.contains_key(self.name) {
            let previous = registry
                .resource_origins
                .get(self.name)
                .copied()
                .unwrap_or_default();
            return Err(Error::Schema(format!(
                "duplicate resource {} first registered at {previous}",
                self.name
            )));
        }
        registry.resource_origins.insert(self.name, registry.origin);
        if self.standalone.is_none() && self.has_collection() {
            registry.report_for::<M>(self.name)?;
        }
        if self.standalone.is_none() && M::STAFF_PERMISSIONS {
            registry
                .access
                .staff_grants
                .insert((std::any::TypeId::of::<M>(), std::any::TypeId::of::<Site>()));
        }
        #[cfg(feature = "i18n")]
        let translated = registry.endpoints.len();
        let views = std::mem::take(&mut self.views);
        let operation_ids = std::mem::take(&mut self.operation_ids);
        registry.requires_accounts |= !self.read_only || self.admin.is_some();
        let resource = Arc::new(self);
        registry
            .access
            .resources
            .insert(resource.name, resource.clone());
        if !resource.tasks.is_empty() {
            registry
                .tasks
                .resources
                .insert(resource.name, resource.clone());
        }
        for mut route in views {
            route.projection(resource.description(), resource.organization_kind())?;
            let bound = resource.clone();
            route.bind(registry, move |ctx| ListView::new(ctx, bound.clone()))?;
        }
        // Only generated routes inherit a namespace. Explicit service names,
        // including views of this resource, have already been registered.
        let first = registry.endpoints.len();
        if M::STAFF_PERMISSIONS && resource.organization.is_none() && resource.admin.is_some() {
            registry
                .staff_models
                .entry(M::NAME)
                .or_default()
                .push(resource.clone());
        }
        // Implicit inline children have staff permissions and history but
        // no independent URLs or parent selector. Only the parent's group
        // can supply an authorized parent key.
        if resource
            .standalone
            .as_ref()
            .is_some_and(|owner| owner.inline_only)
        {
            return Ok(resource);
        }
        registry.sites.register(&resource)?;
        resource.register_admin_pages(registry)?;
        resource.register_routes(registry)?;
        #[cfg(feature = "i18n")]
        {
            resource.translation_keys(&mut registry.translations);
            let scope = Arc::new(crate::i18n::Scope {
                name: resource.name,
                children: resource
                    .inlines(false)
                    .map(|group| (group.name(), group.resource_name()))
                    .collect(),
            });
            for endpoint in &mut registry.endpoints[translated..] {
                endpoint.translation_scope = Some(scope.clone());
            }
        }
        let generated = &mut registry.endpoints[first..];
        for ep in generated.iter_mut() {
            ep.namespace = resource.namespace();
        }
        operation_ids.assign(resource.name, resource.prefix(), generated)?;
        Ok(resource)
    }
}

/// A typed view cannot swap a projected resource for a more permissive one.
/// The optional item cache lives only as long as this single read request.
pub struct ListView<M, Site = ()> {
    ctx: Context,
    resource: Arc<Resource<M, Site>>,
    items: std::collections::HashMap<crate::data::ObjectId, serde_json::Value>,
    member: Option<Box<read::MemberSnapshot>>,
    admin_columns: Option<Vec<&'static Field>>,
}

impl<M, Site> std::ops::Deref for ListView<M, Site> {
    type Target = Context;
    fn deref(&self) -> &Context {
        &self.ctx
    }
}
