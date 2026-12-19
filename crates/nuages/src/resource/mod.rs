//! One registered resource owns the model policy, allowed inputs and routes.
//! The model and the app do not depend on a particular HTTP or SQL backend.
mod bind;
mod command;
#[cfg(feature = "images")]
mod covers;
mod http;
mod read;

use std::{collections::BTreeSet, marker::PhantomData, sync::Arc};

use crate::{
    Error, Result,
    app::Registry,
    auth::Actor,
    data::{Assignment, Column, Field, Filter, Kind, Model, Order, Query, ReadSchema},
    web::Context,
};

pub use read::Objects;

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
    marker: PhantomData<fn() -> M>,
}

impl<M> FieldAccess<M> {
    pub fn schema() -> Self {
        Self {
            hidden: BTreeSet::new(),
            marker: PhantomData,
        }
    }
    pub fn hide<T>(&mut self, column: Column<M, T>) {
        self.hidden.insert(column.field().name);
    }

    pub(crate) fn permits(&self, field: &Field) -> bool {
        !self.hidden.contains(field.name)
    }
}

/// Scope is mandatory, including for automatically generated views. An app
/// explicitly opts into each type of change. Staff status alone grants nothing.
///
/// A project can implement `Policy<MySite>` for a model from another crate
/// by declaring its own marker type `MySite`. Mount that model with
/// `Resource::<ModelType, MySite>::new()`. Every resource for the same model
/// in one app must select the same policy. The marker holds no runtime data.
pub trait Policy<Site = ()>: Model {
    fn scope(actor: Option<&Actor>) -> Filter<Self>;
    fn fields(_actor: Option<&Actor>) -> FieldAccess<Self> {
        FieldAccess::schema()
    }
    fn restrict(&self, _actor: Option<&Actor>, _fields: &mut FieldAccess<Self>) {}
    fn can_create(_actor: &Actor) -> bool {
        false
    }
    fn allows(&self, _actor: &Actor, _action: Action) -> bool {
        false
    }
    fn can_admin(_actor: &Actor) -> bool {
        false
    }
}

pub struct Admin<M> {
    base: String,
    columns: Vec<&'static Field>,
    action: Option<Action>,
    bulk: Option<Action>,
    _model: PhantomData<fn() -> M>,
}

impl<M> Admin<M> {
    pub fn at(base: &str) -> Self {
        Self {
            base: base.to_owned(),
            columns: vec![],
            action: None,
            bulk: None,
            _model: PhantomData,
        }
    }
    pub fn column<T>(mut self, f: Column<M, T>) -> Self {
        self.columns.push(f.field());
        self
    }
    pub fn action(mut self, a: Action) -> Self {
        self.action = Some(a);
        self
    }
    pub fn bulk_action(mut self, a: Action) -> Self {
        self.bulk = Some(a);
        self
    }
}

type ViewFactory<M, Site> =
    Box<dyn FnOnce(Arc<Resource<M, Site>>) -> crate::web::Endpoint + Send + Sync>;
type Scope<M> = fn(Option<&Actor>) -> Filter<M>;
type Transition<M> = fn(&M) -> Result<Vec<Assignment<M>>>;

struct Operation<M> {
    action: Action,
    slug: &'static str,
    apply: Transition<M>,
}

pub struct Resource<M, Site = ()> {
    _site: PhantomData<fn() -> Site>,
    name: &'static str,
    pages: Option<String>,
    api: Option<String>,
    admin: Option<Admin<M>>,
    search: Option<&'static Field>,
    flag: Option<&'static Field>,
    order: Option<Order<M>>,
    size: u32,
    transition: Option<Operation<M>>,
    extra_action: bool,
    notify: Option<Action>,
    projection: Option<&'static [&'static str]>,
    restrictions: Vec<Scope<M>>,
    lists: Vec<ViewFactory<M, Site>>,
    read_only: bool,
    detail: &'static str,
    editorial: bool,
    #[cfg(feature = "images")]
    image: Option<crate::ImageOptions>,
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
            pages: None,
            api: None,
            admin: None,
            search: None,
            flag: None,
            order: None,
            size: 20,
            transition: None,
            extra_action: false,
            notify: None,
            projection: None,
            restrictions: Vec::new(),
            lists: vec![],
            read_only: false,
            detail: "detail.html",
            editorial: false,
            #[cfg(feature = "images")]
            image: None,
        }
    }

    pub fn name(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }
    pub fn pages(mut self, base: &str) -> Self {
        self.pages = Some(base.to_owned());
        self
    }
    pub fn api(mut self, base: &str) -> Self {
        self.api = Some(base.to_owned());
        self
    }
    pub fn admin(mut self, admin: Admin<M>) -> Self {
        self.admin = Some(admin);
        self
    }
    pub fn search(mut self, text: Column<M, String>) -> Self {
        self.search = Some(text.field());
        self
    }
    pub fn filter_by(mut self, flag: Column<M, bool>) -> Self {
        self.flag = Some(flag.field());
        self
    }
    pub fn order_by(mut self, order: Order<M>) -> Self {
        self.order = Some(order);
        self
    }
    /// Register an authenticated JSON list view on this resource. The schema,
    /// scope, projection and page size all come from the same declaration.
    pub fn list_view<F, Fut>(mut self, name: &'static str, path: &str, handler: F) -> Self
    where
        F: Fn(ListView<M, Site>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<crate::Response>> + Send + 'static,
    {
        use crate::{
            spec,
            web::{BodyKind, Endpoint, Format},
        };
        let path = path.to_owned();
        self.lists.push(Box::new(move |resource| {
            let schema = spec::Fields(M::FIELDS, resource.projection);
            let handler = Arc::new(handler);
            Endpoint::new(
                name,
                axum::http::Method::GET,
                path,
                Format::Api,
                BodyKind::Empty,
                Some(spec::Operation::Custom(schema)),
                move |ctx| {
                    let handler = handler.clone();
                    let resource = resource.clone();
                    async move {
                        ctx.require_user()?;
                        crate::input::only(&ctx.query, &["page"])?;
                        handler(ListView {
                            ctx,
                            resource,
                            items: Default::default(),
                        })
                        .await
                    }
                },
            )
        }));
        self
    }
    pub fn page_size(mut self, size: u32) -> Self {
        self.size = size;
        self
    }
    /// Opt in to the built-in article layout for a title and a body of text.
    /// Other resources render their selected fields as labeled values.
    pub fn article_layout(mut self) -> Self {
        self.editorial = true;
        self
    }
    pub fn detail_template(mut self, name: &'static str) -> Self {
        self.detail = name;
        self
    }
    /// A named, immutable subset of the allowed response. Never enables writes.
    pub fn schema<S: ReadSchema<M>>(mut self) -> Self {
        self.projection = Some(S::FIELDS);
        self.read_only = true;
        self
    }
    /// Intersect the policy scope and every earlier restriction with this one.
    pub fn narrow(mut self, predicate: fn(Option<&Actor>) -> Filter<M>) -> Self {
        self.restrictions.push(predicate);
        self
    }
    fn includes(&self, field: &Field) -> bool {
        self.projection.is_none_or(|s| s.contains(&field.name))
    }
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    pub fn action(mut self, action: Action, slug: &'static str, apply: Transition<M>) -> Self {
        self.extra_action |= self.transition.is_some();
        self.transition = Some(Operation {
            action,
            slug,
            apply,
        });
        self
    }
    pub fn notify(mut self, action: Action) -> Self {
        self.notify = Some(action);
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

    fn relation(&self) -> Option<&'static Field> {
        M::FIELDS
            .iter()
            .find(|f| self.includes(f) && !f.related.is_empty())
    }

    fn admin_allows(&self, actor: Option<&Actor>) -> bool {
        self.admin.is_some() && actor.is_some_and(|a| a.is_staff() && M::can_admin(a))
    }

    fn can_create(&self, actor: Option<&Actor>) -> bool {
        !self.read_only && actor.is_some_and(M::can_create)
    }

    fn access(actor: Option<&Actor>, row: Option<&M>) -> FieldAccess<M> {
        let mut fields = M::fields(actor);
        if let Some(row) = row {
            let mut row_fields = FieldAccess::schema();
            row.restrict(actor, &mut row_fields);
            fields.hidden.extend(row_fields.hidden)
        }
        fields
    }

    fn query(&self, actor: Option<&Actor>) -> Result<Query<M>> {
        let order = self.order.unwrap_or(Order::new(M::field("id")?, true)?);
        if !M::fields(actor).permits(order.field()) {
            return Err(Error::Forbidden);
        }
        let scope = self
            .restrictions
            .iter()
            .fold(M::scope(actor), |scope, predicate| {
                scope.and(predicate(actor))
            });
        Ok(Query::new(scope).order_by(order))
    }

    fn validate(&self) -> Result<()> {
        let fail = |reason: &str| Error::Schema(format!("{}: {reason}", self.name));
        if M::SCOPE.is_some() {
            return Err(fail(
                "scoped models need a service command with verified membership",
            ));
        }
        if self.extra_action {
            return Err(fail("P0 supports one named transition per resource"));
        }
        if self.name.is_empty()
            || !self
                .name
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
        {
            return Err(fail("invalid resource name"));
        }
        if self.editorial
            && !["title", "content"].iter().all(|n| {
                M::field(n).is_ok_and(|f| f.kind == Kind::Text && f.readable && self.includes(f))
            })
        {
            return Err(fail(
                "article layout needs readable title and content fields",
            ));
        }
        if let Some(admin) = &self.admin {
            if admin.bulk.is_some() && Self::revision().is_none() {
                return Err(fail("bulk changes require a revision"));
            }
            let mut unique = BTreeSet::new();
            if !admin.columns.iter().all(|f| unique.insert(f.name)) {
                return Err(fail("duplicate admin column"));
            }
        }
        if self.size == 0 {
            return Err(fail("page size must be positive"));
        }
        if self.pages.is_none() && self.api.is_none() && self.admin.is_none() {
            return Err(fail("register a page, API or admin path"));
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
        if !M::field("id")?.readable
            || !self.includes(M::field("id")?)
            || (!self.read_only && Self::revision().is_some_and(|f| !f.readable))
        {
            return Err(fail("the HTTP schema must include id and any revision"));
        }
        if self.read_only && (self.transition.is_some() || self.admin.is_some() || self.has_cover())
        {
            return Err(fail("read-only resource cannot declare write operations"));
        }
        if (self.has_cover() || self.notify.is_some()) && Self::revision().is_none() {
            return Err(fail("covers and event delivery require a revision"));
        }
        for base in self
            .pages
            .iter()
            .chain(self.api.iter())
            .chain(self.admin.iter().map(|a| &a.base))
        {
            if !crate::web::valid_base(base) {
                return Err(fail(&format!("invalid base path {base}")));
            }
        }
        if let Some(t) = &self.transition
            && (!matches!(t.action,Action::Named(s) if !s.is_empty())
                || t.slug.is_empty()
                || !t
                    .slug
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        {
            return Err(fail("invalid named action"));
        }
        let action = self.transition.as_ref().map(|t| t.action);
        let unknown = |a: Option<Action>| a.is_some() && a != action;
        if unknown(self.notify)
            || self
                .admin
                .as_ref()
                .is_some_and(|a| unknown(a.action) || unknown(a.bulk))
        {
            return Err(fail(
                "register the action before adding it to admin or notifications",
            ));
        }
        if M::FIELDS.iter().filter(|f| !f.related.is_empty()).count() > 1 {
            return Err(fail("only one account projection is supported"));
        }
        for f in M::FIELDS {
            if !f.related.is_empty()
                && (f.nullable || f.related.iter().any(|s| !["id", "username"].contains(s)))
            {
                return Err(fail("only non-null public account fields may be projected"));
            }
        }
        for f in self
            .search
            .iter()
            .chain(self.flag.iter())
            .copied()
            .chain(self.order.iter().map(|o| o.field()))
            .chain(self.admin.iter().flat_map(|a| a.columns.iter().copied()))
        {
            if !f.readable || !self.includes(f) || M::field(f.name)? != f {
                return Err(fail(&format!("{} is not a readable column", f.name)));
            }
        }
        Ok(())
    }

    pub(crate) fn install(mut self, registry: &mut Registry) -> Result<()> {
        self.validate()?;
        registry.mount::<M, Site>()?;
        if M::FIELDS
            .iter()
            .any(|f| f.from_actor || !f.related.is_empty())
        {
            registry.requires_accounts = true;
        }
        if self.pages.is_some() {
            registry.detail_templates.insert(self.detail);
        }
        registry.jobs |= self.notify.is_some();
        #[cfg(feature = "images")]
        if let Some(options) = &self.image {
            options.validate()?;
            registry.image_options.insert(self.name, options.clone());
        }
        if !registry.resources.insert(self.name) {
            return Err(Error::Schema(format!("duplicate resource {}", self.name)));
        }
        let lists = std::mem::take(&mut self.lists);
        registry.requires_accounts |= !lists.is_empty() || !self.read_only;
        let resource = Arc::new(self);
        for view in lists {
            registry.endpoints.push(view(resource.clone()));
        }
        resource.register_routes(registry)
    }
}

/// A typed view cannot swap a projected resource for a more permissive one.
/// The optional item cache lives only as long as this single read request.
pub struct ListView<M, Site = ()> {
    ctx: Context,
    resource: Arc<Resource<M, Site>>,
    items: std::collections::HashMap<i64, serde_json::Value>,
}

impl<M, Site> std::ops::Deref for ListView<M, Site> {
    type Target = Context;
    fn deref(&self) -> &Context {
        &self.ctx
    }
}
