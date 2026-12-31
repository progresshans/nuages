//! Per-application staff surfaces. The editor never installs a public API,
//! selects the model's public policy, or registers a second storage model.
mod references;
use super::{Admin, Column, FieldOptions, Policy, Resource, Schema};
use crate::{
    App, Error, Result,
    app::{Registration, Registry},
    data::{
        ColumnReader, Entity, Field, HasColumns, Json, Key, Kind, Model, Order, OrderTerms,
        RecordKey, Revision, Row, Selection, TextRule, UuidKey,
    },
};
pub(super) use references::Reference;
use std::{any::TypeId, marker::PhantomData};

type TaskRow = Box<dyn std::any::Any + Send>;

pub(super) struct Owner {
    pub task_row: fn(TaskRow) -> Result<TaskRow>,
    pub model: std::any::TypeId,
    pub inline_only: bool,
    pub references: Vec<Reference>,
    pub register: fn(&mut Registry) -> Result<()>,
    #[cfg(feature = "cache")]
    pub invalidate: fn(&mut crate::data::Transaction),
}

// A separate policy receiver allows an application to keep its own
// impl Policy for M without overlapping blanket implementations. Only the
// editor changes view metadata. Both SQL and decoding use M's storage.
#[doc(hidden)]
pub struct StaffRow<M>(M);

#[doc(hidden)]
pub trait EditorKey<M: Model<Id = Self>>: RecordKey<M> {
    type Key: RecordKey<StaffRow<M>>;
    fn for_editor(self) -> Self::Key;
}

impl<M: Model<Id = Self>> EditorKey<M> for Key<M> {
    type Key = Key<StaffRow<M>>;
    fn for_editor(self) -> Self::Key {
        self.typed()
    }
}

impl<M: Model<Id = Self>> EditorKey<M> for UuidKey<M> {
    type Key = UuidKey<StaffRow<M>>;
    fn for_editor(self) -> Self::Key {
        self.typed()
    }
}

impl<M: Model> Entity for StaffRow<M> {
    const KEY_KIND: Kind = M::KEY_KIND;
    const TABLE: &'static str = M::TABLE;
    const COLUMNS: &'static [&'static str] = M::COLUMNS;
}

impl<M: Model> Model for StaffRow<M>
where
    M::Id: EditorKey<M>,
{
    type Id = <M::Id as EditorKey<M>>::Key;
    const NAME: &'static str = M::NAME;
    const RUST_NAME: &'static str = M::RUST_NAME;
    const FIELDS: &'static [Field] = M::ADMIN_FIELDS;
    const COLUMN_READERS: &'static [ColumnReader] = M::COLUMN_READERS;
    const AUDIT_REQUIRED: bool = M::AUDIT_REQUIRED;
    const READ_ALL: bool = M::READ_ALL;
    const SCOPE: Option<&'static str> = M::SCOPE;
    const PERIODS: &'static [crate::data::PeriodRule] = M::PERIODS;
    const UNIQUE: &'static [&'static [&'static str]] = M::UNIQUE;
    const INDEXES: &'static [&'static [&'static str]] = M::INDEXES;

    fn insert_default(name: &str) -> Option<Result<crate::data::Scalar>> {
        M::insert_default(name)
    }
    fn validator(name: &str) -> Option<crate::data::FieldValidator> {
        M::validator(name)
    }
    fn text_rule(name: &str) -> Option<TextRule> {
        M::text_rule(name)
    }
    fn id(&self) -> Self::Id {
        self.0.id().for_editor()
    }
    fn revision(&self) -> Option<Revision> {
        self.0.revision()
    }
    fn value(&self, field: &Field) -> Json {
        self.0.value(field)
    }
    fn decode(row: &Row) -> Result<Self> {
        M::decode(row).map(Self)
    }
}

impl<M: Model> Policy for StaffRow<M>
where
    M::Id: EditorKey<M>,
{
    const STAFF_PERMISSIONS: bool = true;
}

mod children;
mod screens;

type Fields = Vec<&'static Field>;

#[derive(Default)]
struct Options {
    base: Option<String>,
    label: Option<&'static str>,
    group: Option<&'static str>,
    inlines: Vec<Result<super::inline::Plan>>,
    refinements: Vec<(&'static Field, FieldOptions)>,
    columns: Fields,
    list_edit: Fields,
    search: Fields,
    filters: Fields,
    sortable: Fields,
    order: Vec<Order<()>>,
    references: Vec<Result<Reference>>,
    read_only: bool,
    history_names: bool,
    page_size: Option<u32>,
    pages: Vec<screens::Page>,
    callbacks: Vec<super::functions::Callback>,
}

struct Entry {
    origin: Registration,
    target: Target,
    options: Options,
}

enum Target {
    Model(fn(App, Registration, Options) -> App),
    Resource { name: &'static str, ty: TypeId },
}

pub(super) struct Binding {
    origin: Registration,
    ty: TypeId,
    options: Options,
}

impl super::site::Sites {
    pub(crate) fn validate_bindings(&self) -> Result<()> {
        if let Some((name, binding)) = self.bindings.first_key_value() {
            return Err(Error::Schema(format!(
                "admin for {name} at {} has no matching mounted resource",
                binding.origin
            )));
        }
        Ok(())
    }
}

/// Configure independent staff pages. One registration installs the model's
/// editor, change history, and normal staff permission checks. Grant the
/// required permissions separately. Ordinary model access remains unchanged.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "library.Book", table = "library_book")]
/// struct Book { id: Key<Self>, title: String }
///
/// fn register(admin: &mut AdminSite) {
///     admin.register::<Book>();
/// }
///
/// let app = App::new("Library").accounts(Accounts::username())
///     .admin_site("/admin/").admin(register);
/// ```
#[derive(Default)]
pub struct AdminSite {
    entries: Vec<Entry>,
}

impl App {
    /// Install a module's staff registrations. Use [App::admin_site] to
    /// place a shared directory and permission screen on the same application.
    pub fn admin(self, register: impl FnOnce(&mut AdminSite)) -> Self {
        let mut site = AdminSite::default();
        register(&mut site);
        site.entries.into_iter().fold(self, |app, entry| {
            let Entry {
                origin,
                target,
                options,
            } = entry;
            match target {
                Target::Model(install) => install(app, origin, options),
                Target::Resource { name, ty } => {
                    app.register_at(origin, "admin", name, |registry| {
                        let bindings = &mut registry.sites.bindings;
                        if let Some(first) = bindings.get(name) {
                            return Err(Error::Schema(format!(
                                "duplicate admin for {name} first registered at {}",
                                first.origin
                            )));
                        }
                        bindings.insert(
                            name,
                            Binding {
                                origin,
                                ty,
                                options,
                            },
                        );
                        Ok(())
                    })
                }
            }
        })
    }
}

impl AdminSite {
    /// Register a staff-only CRUD interface below the site's root.
    /// A [Policy] on an independent public resource does not affect
    /// this editor. Use [Self::resource] for a protected model.
    #[track_caller]
    pub fn register<M: Model>(&mut self) -> AdminRegistration<'_, M>
    where
        M::Id: EditorKey<M>,
    {
        self.entry(Target::Model(install::<M>))
    }

    /// Configure the staff UI on a named top-level resource, in either
    /// declaration order. Keeps its policy, projection, membership and audit.
    /// No API route is added. A second editor for that resource is an error.
    #[track_caller]
    pub fn resource<M: Policy<Site>, Site: 'static>(
        &mut self,
        handle: super::ResourceHandle<M, Site>,
    ) -> AdminRegistration<'_, M, Resource<M, Site>> {
        self.entry(Target::Resource {
            name: handle.name,
            ty: TypeId::of::<Resource<M, Site>>(),
        })
    }

    #[track_caller]
    fn entry<M, TargetKind>(&mut self, target: Target) -> AdminRegistration<'_, M, TargetKind> {
        let slot = self.entries.len();
        self.entries.push(Entry {
            origin: Registration::caller(),
            target,
            options: Options::default(),
        });
        AdminRegistration {
            options: &mut self.entries[slot].options,
            model: PhantomData,
        }
    }
}

/// Staff settings for [AdminSite::register] and [AdminSite::resource].
pub struct AdminRegistration<'a, M, TargetKind = ()> {
    options: &'a mut Options,
    model: PhantomData<fn() -> (M, TargetKind)>,
}

impl<M> AdminRegistration<'_, M> {
    /// Refine a non-reference field using the same rules as [Schema::field].
    /// Changes apply only to this editor, never to direct reads or writes.
    pub fn field<T>(self, column: Column<M, T>, options: FieldOptions) -> Self {
        self.options.refinements.push((column.field(), options));
        self
    }
}

impl<M, K> AdminRegistration<'_, M, K> {
    /// Register an asynchronous, staff-only action on selected list rows.
    /// A writable action requires the normal permission to edit every row.
    pub fn action<F, Fut>(self, slug: &'static str, handler: F) -> Self
    where
        M: Model,
        F: Fn(super::AdminSelection<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<super::AdminResult>> + Send + 'static,
    {
        self.action_with(super::AdminAction::new(slug, handler))
    }

    /// Register a configured action with optional additional restrictions.
    pub fn action_with(self, action: super::AdminAction<M>) -> Self {
        self.options.callbacks.push(action.callback);
        self
    }

    pub fn at(self, path: &str) -> Self {
        self.options.base = Some(path.to_owned());
        self
    }

    pub fn label(self, label: &'static str) -> Self {
        self.options.label = Some(label);
        self
    }

    pub fn group(self, group: &'static str) -> Self {
        self.options.group = Some(group);
        self
    }

    pub fn page_size(self, size: u32) -> Self {
        self.options.page_size = Some(size);
        self
    }

    pub fn read_only(self) -> Self {
        self.options.read_only = true;
        self
    }

    pub fn history_with_names(self) -> Self {
        self.options.history_names = true;
        self
    }
}

impl<M: Model + HasColumns, K> AdminRegistration<'_, M, K> {
    /// Choose the visible list columns in order.
    pub fn list<S: Selection<M>>(self, select: impl FnOnce(&M::Columns) -> S) -> Self {
        select(M::cols()).declared_fields(&mut self.options.columns);
        self
    }

    /// Edit one or more visible scalar columns on selected rows. The model
    /// must expose a revision. The batch and its history commit together.
    pub fn list_edit<S: Selection<M>>(self, select: impl FnOnce(&M::Columns) -> S) -> Self {
        select(M::cols()).declared_fields(&mut self.options.list_edit);
        self
    }

    /// Search readable local text columns.
    pub fn search<S: Selection<M>>(self, select: impl FnOnce(&M::Columns) -> S) -> Self {
        select(M::cols()).declared_fields(&mut self.options.search);
        self
    }

    /// Expose exact filters on readable columns.
    pub fn filter_by<S: Selection<M>>(self, select: impl FnOnce(&M::Columns) -> S) -> Self {
        select(M::cols()).declared_fields(&mut self.options.filters);
        self
    }

    /// Permit explicit list ordering by readable columns.
    pub fn sortable<S: Selection<M>>(self, select: impl FnOnce(&M::Columns) -> S) -> Self {
        select(M::cols()).declared_fields(&mut self.options.sortable);
        self
    }

    /// Replace the model order for this staff list only.
    pub fn order_by<T: OrderTerms<Order<M>>>(self, select: impl FnOnce(&M::Columns) -> T) -> Self {
        let mut terms = Vec::new();
        select(M::cols()).append_to(&mut terms);
        self.options.order = terms.into_iter().map(Order::erased).collect();
        self
    }
}

fn field_for<M: Model, E: Model>(f: &'static Field) -> Result<&'static Field> {
    if M::field(f.name)? != f {
        return Err(Error::Invalid("admin column"));
    }
    E::field(f.name)
}

impl Options {
    // StaffRow changes the field descriptors for schema-free editors.
    // Protected resources continue to use their original model fields.
    fn editor<M: Model, E: Model>(&mut self) -> Result<Admin<E>> {
        let fields = |input: &mut Fields| {
            std::mem::take(input)
                .into_iter()
                .map(field_for::<M, E>)
                .collect::<Result<Fields>>()
        };
        let mut admin = self.base.as_deref().map_or_else(Admin::default, Admin::at);
        admin.label = self.label;
        admin.group = self.group;
        admin.inline_plans = self.inlines.drain(..).collect::<Result<_>>()?;
        admin.history_names = self.history_names;
        admin.history = self.history_names;
        admin.read_only = self.read_only;
        admin.columns = fields(&mut self.columns)?;
        admin.list_edit = fields(&mut self.list_edit)?;
        admin.listing.editor_columns(
            fields(&mut self.search)?,
            fields(&mut self.filters)?,
            fields(&mut self.sortable)?,
        );
        admin.size = self.page_size;
        admin.callbacks = std::mem::take(&mut self.callbacks);
        for key in self.order.drain(..) {
            field_for::<M, E>(key.field())?;
            admin.order.push(key.for_editor::<E>()?);
        }
        Ok(admin)
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(crate) fn bind_admin(self, sites: &mut super::site::Sites) -> Result<Self> {
        let Some(Binding {
            origin,
            ty,
            mut options,
        }) = sites.bindings.remove(self.name)
        else {
            return Ok(self);
        };
        let invalid =
            |why: &str| Error::Schema(format!("admin for {} at {origin}: {why}", self.name));
        if ty != TypeId::of::<Self>() {
            return Err(invalid("resource model or policy site mismatch"));
        }
        if self.admin.is_some() {
            return Err(invalid("duplicate admin"));
        }
        if !self.has_collection() && !self.views.is_empty() {
            return Err(invalid(
                "a handler-only view cannot become an independent collection",
            ));
        }
        let editor = options.editor::<M, M>()?;
        let mut resource = self.admin(editor);
        for page in options.pages {
            resource = page.attach(resource);
        }
        Ok(resource)
    }
}

fn install<M: Model>(app: App, origin: Registration, options: Options) -> App
where
    M::Id: EditorKey<M>,
{
    app.defer_mount(origin, "admin", M::NAME, move |registry| {
        editor::<M>(options, None)?.install(registry)
    })
}

// Only the schema-free editor may infer an extra input. A declared schema
// always decides what is readable, create-only, immutable or private.
fn link_option<M: Model>(field: &'static Field) -> Result<FieldOptions> {
    if !M::COLUMNS.contains(&field.column)
        || field.from_actor
        || !field.kind.is_ref()
        || !field.related.is_empty()
        || !field.readable && M::field("id")?.readable
    {
        return Err(Error::Schema(format!(
            "{}.{} cannot be selected by a staff editor",
            M::NAME,
            field.name
        )));
    }
    Ok(if field.readable {
        FieldOptions::new()
    } else {
        FieldOptions::editor_reference()
    })
}

fn editor<M: Model>(
    mut options: Options,
    parent: Option<&'static Field>,
) -> Result<Resource<StaffRow<M>>>
where
    M::Id: EditorKey<M>,
{
    if M::SCOPE.is_some() {
        return Err(Error::Schema(format!(
            "{} needs an organization membership. Register a scoped Resource with Admin",
            M::NAME
        )));
    }
    let mut admin = options.editor::<M, StaffRow<M>>()?;
    admin.group = admin
        .group
        .or_else(|| M::NAME.rsplit_once('.').map(|(group, _)| group));
    let mut resource = Resource::new().name(M::ADMIN_RESOURCE);
    let mut references = options.references.into_iter().collect::<Result<Vec<_>>>()?;
    if !options.refinements.is_empty()
        || parent.is_some()
        || references.iter().any(|r| r.picker.is_some())
    {
        let mut schema = Schema::new();
        if let Some(via) = parent {
            schema = schema.refine(via, link_option::<M>(via)?.create_only());
        }
        for reference in &mut references {
            if let Some(picker) = reference.picker.take() {
                let field = StaffRow::<M>::field(reference.path.via.name)?;
                schema = schema.refine(field, link_option::<M>(field)?);
                admin.pickers.push(picker);
            }
        }
        for (column, options) in options.refinements {
            let field = field_for::<M, StaffRow<M>>(column)?;
            if field.kind.is_ref() {
                return Err(Error::Schema(format!(
                    "{}.{}: staff field options require a non-reference column",
                    M::NAME,
                    field.name
                )));
            }
            schema = schema.refine(field, options);
        }
        resource = resource.with_schema(schema);
    }
    if admin.order.is_empty() {
        for &term in M::DEFAULT_ORDER {
            let term = term.for_editor::<StaffRow<M>>()?;
            if !admin.columns.is_empty() && !admin.columns.contains(&term.field()) {
                return Err(Error::Schema(format!(
                    "{}.{}: admin ordering requires a selected column",
                    M::NAME,
                    term.field().name
                )));
            }
            resource.order.push(term);
        }
    } else {
        resource.order = std::mem::take(&mut admin.order);
    }
    let mut resource = resource.admin(admin);
    resource.standalone = Some(Owner {
        task_row: |row| {
            let row = row
                .downcast::<StaffRow<M>>()
                .map_err(|_| Error::Forbidden)?;
            Ok(Box::new(row.0))
        },
        model: TypeId::of::<M>(),
        references,
        inline_only: parent.is_some(),
        register: Registry::standalone_admin::<M>,
        #[cfg(feature = "cache")]
        invalidate: crate::data::Transaction::cache_changed::<M>,
    });
    for page in options.pages {
        resource = page.attach(resource);
    }
    Ok(resource)
}
