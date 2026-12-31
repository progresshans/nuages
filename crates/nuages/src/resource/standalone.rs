//! Per-application staff surfaces. The editor never installs a public API,
//! selects the model's public policy, or registers a second storage model.
mod references;
use super::{Admin, Column, FieldOptions, Permission, Policy, Resource, Schema};
use crate::{
    App, Error, Result,
    app::{Registration, Registry},
    auth::Actor,
    data::{
        ColumnReader, Entity, Field, HasColumns, Json, Key, Kind, Model, Order, OrderTerms,
        RecordKey, Revision, Row, Selection, TextRule, UuidKey,
    },
};
pub(super) use references::Reference;
use std::marker::PhantomData;

pub(super) struct Owner {
    pub model: std::any::TypeId,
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
    const UNIQUE: &'static [&'static [&'static str]] = M::UNIQUE;
    const INDEXES: &'static [&'static [&'static str]] = M::INDEXES;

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

    fn can_create(actor: &Actor) -> bool {
        // An omitted required secret or relationship cannot be fabricated by
        // the form. Existing rows can still be edited within the schema.
        actor.can_model::<M>(Permission::Add)
            && Self::FIELDS.iter().all(|f| {
                f.create
                    || f.kind.is_key()
                    || f.kind == Kind::Revision
                    || f.from_actor
                    || !f.required_on_create()
            })
    }
}

mod screens;

type Fields = Vec<&'static Field>;

#[derive(Default)]
struct Options {
    base: Option<String>,
    label: Option<&'static str>,
    group: Option<&'static str>,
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
}

struct Entry {
    origin: Registration,
    install: fn(App, Registration, Options) -> App,
    options: Options,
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
/// fn register(site: &mut AdminSite) {
///     site.register::<Book>();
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
            (entry.install)(app, entry.origin, entry.options)
        })
    }
}

impl AdminSite {
    /// Register a staff-only CRUD interface at `/admin/<app>/<model>/`.
    /// A custom [Policy] on the public resource is independent of the
    /// editor. Use a protected resource with its own [Admin] when its
    /// application-specific scope or actions must also govern staff access.
    #[track_caller]
    pub fn register<M: Model>(&mut self) -> AdminRegistration<'_, M>
    where
        M::Id: EditorKey<M>,
    {
        let slot = self.entries.len();
        self.entries.push(Entry {
            origin: Registration::caller(),
            install: install::<M>,
            options: Options::default(),
        });
        AdminRegistration {
            options: &mut self.entries[slot].options,
            model: PhantomData,
        }
    }
}

/// Optional settings for one [AdminSite::register] call.
pub struct AdminRegistration<'a, M> {
    options: &'a mut Options,
    model: PhantomData<fn() -> M>,
}

impl<M> AdminRegistration<'_, M> {
    pub fn at(self, path: &str) -> Self {
        self.options.base = Some(path.to_owned());
        self
    }

    pub fn label(self, label: &'static str) -> Self {
        self.options.label = Some(label);
        self
    }

    /// Refine a non-reference field using the same rules as [Schema::field].
    /// Changes apply only to this editor, never to direct reads or writes.
    pub fn field<T>(self, column: Column<M, T>, options: FieldOptions) -> Self {
        self.options.refinements.push((column.field(), options));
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

impl<M: Model + HasColumns> AdminRegistration<'_, M> {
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

fn install<M: Model>(app: App, origin: Registration, options: Options) -> App
where
    M::Id: EditorKey<M>,
{
    app.register_at(origin, "admin", M::NAME, |registry| {
        if M::SCOPE.is_some() {
            return Err(Error::Schema(format!(
                "{} needs an organization membership. Register a scoped Resource with Admin",
                M::NAME
            )));
        }
        let editor_field = |f: &'static Field| {
            if M::field(f.name)? != f {
                return Err(Error::Invalid("admin column"));
            }
            StaffRow::<M>::field(f.name)
        };
        let fields = |input: Fields| {
            input
                .into_iter()
                .map(editor_field)
                .collect::<Result<Fields>>()
        };
        let base = options.base.unwrap_or_else(|| {
            format!("/admin/{}/", M::NAME.replace('.', "/").to_ascii_lowercase())
        });
        let mut admin = Admin::<StaffRow<M>>::at(&base);
        admin.label = options.label;
        admin.group = options
            .group
            .or_else(|| M::NAME.rsplit_once('.').map(|(group, _)| group));
        admin.history_names = options.history_names;
        admin.read_only = options.read_only;
        admin.columns = fields(options.columns)?;
        admin.list_edit = fields(options.list_edit)?;
        admin.listing.editor_columns(
            fields(options.search)?,
            fields(options.filters)?,
            fields(options.sortable)?,
        );
        let inherited = options.order.is_empty();
        let order = if inherited {
            M::DEFAULT_ORDER
                .iter()
                .copied()
                .map(Order::erased)
                .collect()
        } else {
            options.order
        };
        let mut resource = Resource::new().name(M::ADMIN_RESOURCE);
        if !options.refinements.is_empty() {
            let mut schema = Schema::new();
            for (column, options) in options.refinements {
                let field = editor_field(column)?;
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
        for key in order {
            if M::field(key.field().name)? != key.field() {
                return Err(Error::Invalid("admin order"));
            }
            let term = key.for_editor::<StaffRow<M>>()?;
            // Preserve the inherited-order check. Explicit orders share
            // Resource::validate_order, including the staff link key.
            if inherited && !admin.columns.is_empty() && !admin.columns.contains(&term.field()) {
                return Err(Error::Schema(format!(
                    "{}.{}: admin ordering requires a selected column",
                    M::NAME,
                    term.field().name
                )));
            }
            resource.order.push(term);
        }
        let mut resource = resource.admin(admin);
        resource.standalone = Some(Owner {
            model: std::any::TypeId::of::<M>(),
            references: options.references.into_iter().collect::<Result<_>>()?,
            register: Registry::standalone_admin::<M>,
            #[cfg(feature = "cache")]
            invalidate: crate::data::Transaction::cache_changed::<M>,
        });
        if let Some(size) = options.page_size {
            resource.size = size;
        }
        for page in options.pages {
            resource = page.attach(resource);
        }
        resource.install(registry)
    })
}
