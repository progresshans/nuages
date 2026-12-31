//! Read a mounted resource on the caller's connection. This does not construct
//! an HTTP request and never hands a caller the unprojected model.
use super::{Field, Filter, Order, Policy, QuerySet, Resource, listing::Inputs};
use crate::PageRequest;
use crate::data::lookup;
use crate::{
    Error, Result,
    auth::Actor,
    data::{Page, RecordKey, Transaction, keyed_rows},
    db::Conn,
};
use serde_json::Value;
use std::{marker::PhantomData, sync::Arc};

mod cursor;
mod prefetch;
mod ranking;
pub use ranking::RelatedCount;
mod typed;

/// A typed name shared by a resource builder and its readers. Holds
/// neither an actor nor a query. Each read resolves the actual mount
/// in the caller's application and checks its model and policy type.
pub struct ResourceHandle<M, Site = ()> {
    pub(super) name: &'static str,
    marker: PhantomData<fn() -> (M, Site)>,
}

impl<M, Site> Copy for ResourceHandle<M, Site> {}
impl<M, Site> Clone for ResourceHandle<M, Site> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M: Policy<Site>, Site: 'static> ResourceHandle<M, Site> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            marker: PhantomData,
        }
    }

    /// Start the named builder, to be registered with [crate::App::mount].
    pub fn builder(self) -> Resource<M, Site> {
        Resource::new().name(self.name)
    }

    /// Read on the transaction or command's existing connection.
    pub fn read(self, tx: &mut Transaction) -> Result<ResourceQuery<'_, M, Site>> {
        tx.resource_for(self.name)
    }
}

/// A reusable selection through the named resource's projection and policy.
/// Obtain this from [Transaction::resource] or an authenticated [crate::Command].
pub type ResourceQuery<'a, M, Site = ()> = QuerySet<M, ReportSource<'a, M, Site>, Value>;

#[doc(hidden)]
pub struct ReportSource<'a, M, Site> {
    tx: &'a mut Transaction,
    resource: Arc<Resource<M, Site>>,
    actor: Option<Arc<Actor>>,
    organization: Option<String>,
    extra: Filter<M>,
    order: Vec<Order<M>>,
}

impl Transaction {
    /// Use an application-selected mount name, e.g. `"board.cards"`. Plain
    /// transactions read as anonymous. Commands use the account checked when
    /// the current transaction began. No direct storage access is granted.
    pub fn resource<M: Policy>(&mut self, name: &str) -> Result<ResourceQuery<'_, M>> {
        self.resource_for::<M, ()>(name)
    }

    /// Select the application's marker when it implements `Policy<Site>`.
    pub fn resource_for<M: Policy<Site>, Site: 'static>(
        &mut self,
        name: &str,
    ) -> Result<ResourceQuery<'_, M, Site>> {
        self.check_ready()?;
        let resource = self
            .storage
            .resources
            .get(name)
            .ok_or(Error::NotFound)?
            .clone()
            .downcast::<Resource<M, Site>>()
            .map_err(|_| Error::Forbidden)?;
        // A view-only projection can carry additional rules in its handler.
        // It is never an independent collection available to a report.
        if !resource.has_collection() {
            return Err(Error::Forbidden);
        }
        Ok(ResourceQuery::from_source(ReportSource {
            resource,
            actor: self.reader.clone(),
            tx: self,
            organization: None,
            extra: Filter::all(),
            order: Vec::new(),
        }))
    }
}

impl<M: Policy<Site>, Site: 'static> ResourceQuery<'_, M, Site> {
    /// Apply an additional condition on visible, local scalar columns.
    /// Put private business conditions in the registered scope instead.
    pub fn filter_expr(mut self, predicate: impl Into<Filter<M>>) -> Self {
        self.source.extra = self.source.extra.and(predicate.into());
        self
    }

    crate::data::column_selectors!(M);

    /// Reborrow the transaction with the same mount, actor, organization,
    /// filters and order. Subsequent reads still check membership.
    pub fn branch(&mut self) -> ResourceQuery<'_, M, Site> {
        ResourceQuery::from_source(ReportSource {
            tx: self.source.tx,
            resource: self.source.resource.clone(),
            actor: self.source.actor.clone(),
            organization: self.source.organization.clone(),
            extra: self.source.extra.clone(),
            order: self.source.order.clone(),
        })
    }

    /// Narrow a branch on the same connection. Finishing it leaves the
    /// parent's predicates and ordering untouched.
    pub fn refine(&mut self, predicate: Filter<M>) -> ResourceQuery<'_, M, Site> {
        self.branch().filter_expr(predicate)
    }

    /// Select a candidate for a scoped resource. Its registered membership
    /// check still runs on this connection and cannot switch an active scope.
    pub fn in_organization(mut self, key: impl ToString) -> Self {
        self.source.organization = Some(key.to_string());
        self
    }

    async fn prepare(&mut self) -> Result<(&mut Conn, Selection<'_, M, Site>)> {
        self.prepare_for(ReadMode::Collection).await
    }

    async fn prepare_for(&mut self, mode: ReadMode) -> Result<(&mut Conn, Selection<'_, M, Site>)> {
        self.source.tx.check_ready()?;
        let resource = &self.source.resource;
        if let Some(org) = &resource.organization {
            let key = self
                .source
                .organization
                .clone()
                .or_else(|| self.source.tx.organization().map(|(_, id)| id.to_string()))
                .ok_or(Error::Forbidden)?;
            let actor = self.source.actor.as_mut().ok_or(Error::LoginRequired)?;
            org.admit(self.source.tx, Arc::make_mut(actor), &key)
                .await?;
        } else if self.source.organization.is_some() {
            return Err(Error::Forbidden);
        }
        let actor = self.source.actor.as_deref();
        let columns = if resource.pages.is_none() && resource.api.is_none() {
            if !resource.admin_allows(actor) {
                return Err(Error::Forbidden);
            }
            Some(resource.columns(actor, true))
        } else {
            None
        };
        let selection = Selection::new(
            resource,
            actor,
            &self.source.extra,
            &self.source.order,
            mode,
            columns,
        )?;
        Ok((self.source.tx.connection_mut(), selection))
    }

    /// Hidden or missing records yield NotFound for a key and None in a list.
    pub async fn get<K: lookup::Keys<M>>(&mut self, keys: K) -> Result<lookup::Rows<M, K, Value>> {
        lookup::read!(self, keys, M, Value)
    }

    async fn get_one(&mut self, id: M::Id) -> Result<Value> {
        let (db, selected) = self.prepare_for(ReadMode::Keys).await?;
        selected.get(db, id).await
    }

    /// Read projected items in input order. Repeats retain their positions.
    /// Missing, filtered and individually masked keys all yield None. The
    /// projection itself must expose the key. Use a snapshot if multiple
    /// statements must see one point in time.
    pub async fn get_many(&mut self, ids: &[M::Id]) -> Result<Vec<Option<Value>>> {
        let (db, selected) = self.prepare_for(ReadMode::Keys).await?;
        selected.get_many(db, ids).await
    }

    /// Require exactly one visible match. An empty selection yields
    /// [Error::NotFound] and a second match yields [Error::MultipleObjects].
    pub async fn one(&mut self) -> Result<Value> {
        let (db, selected) = self.prepare().await?;
        selected.one(db).await
    }

    /// Return the first projected record allowed by the current scope,
    /// predicates and ordering. A selection without matches returns None.
    pub async fn first(&mut self) -> Result<Option<Value>> {
        let (db, selected) = self.prepare().await?;
        selected.first(db).await
    }

    pub(super) async fn visible_rows(&mut self, bounds: crate::data::Bounds) -> Result<Vec<Value>> {
        let (db, selected) = self.prepare().await?;
        selected.visible_rows(db, bounds).await
    }

    /// Read a numbered page without consuming the selection.
    /// Pass `2` for the registered size or `(2, 5)` for five items per page.
    pub async fn page(&mut self, number: impl Into<PageRequest> + Send) -> Result<Page<Value>> {
        let (db, selected) = self.prepare().await?;
        selected.page(db, number.into()).await
    }

    /// Count matches using the same policy inputs as the page.
    pub async fn count(&mut self) -> Result<i64> {
        let (db, selected) = self.prepare().await?;
        selected.count(db).await
    }

    /// Test for a visible match, including row-specific input restrictions.
    pub async fn exists(&mut self) -> Result<bool> {
        let (db, selected) = self.prepare().await?;
        selected.exists(db).await
    }
}

// Only an unordered key read omits a registered list default. Explicit
// order and filter columns remain inputs even if they match the default.
#[derive(Clone, Copy)]
pub(super) enum ReadMode {
    Collection,
    Keys,
}

/// A prepared read has no pool or stored results. Its caller owns the
/// connection and the scope check for this execution.
pub(super) struct Selection<'a, M, Site> {
    resource: &'a Resource<M, Site>,
    actor: Option<&'a Actor>,
    query: QuerySet<M>,
    explicit_order: bool,
    inputs: Inputs<'static>,
    columns: Option<Vec<&'static Field>>,
}

impl<'a, M: Policy<Site>, Site: 'static> Selection<'a, M, Site> {
    fn page_size(&self) -> u32 {
        self.resource.list_size(self.columns.is_some())
    }

    pub(super) fn new(
        resource: &'a Resource<M, Site>,
        actor: Option<&'a Actor>,
        filter: &Filter<M>,
        order: &[Order<M>],
        mode: ReadMode,
        columns: Option<Vec<&'static Field>>,
    ) -> Result<Self> {
        let mut fields = filter.local_fields()?;
        fields.extend(order.iter().map(|term| term.field()));
        if !fields.is_empty() {
            let allowed = M::fields(actor);
            for f in &fields {
                Self::require_scalar(resource, &allowed, columns.as_deref(), f)?;
            }
        }
        let mut inputs = Inputs::default();
        let query = if order.is_empty() && matches!(mode, ReadMode::Keys) {
            resource.key_query(actor)?
        } else {
            let terms = if order.is_empty() {
                let staff = columns.is_some();
                resource.default_order_inputs(staff, &mut inputs);
                resource.list_order(staff)
            } else {
                order
            };
            resource.query_with_order(actor, terms)?
        };
        let mut query = query.filter_expr(filter.clone());
        inputs.require::<M, Site>(&mut query, fields);
        Ok(Self {
            resource,
            actor,
            query,
            explicit_order: !order.is_empty(),
            inputs,
            columns,
        })
    }

    fn require_scalar(
        resource: &Resource<M, Site>,
        access: &super::FieldAccess<M>,
        columns: Option<&[&Field]>,
        field: &Field,
    ) -> Result<()> {
        if !resource.list_scalar(field)
            || !access.permits(field)
            || columns.is_some_and(|allowed| !allowed.contains(&field))
        {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    // An app may group a named view by a route key (e.g. an event track)
    // omitted from a card. Keep the base field and row policy, and never
    // widen an admin's columns or allow a relationship traversal.
    pub(super) fn narrow(&mut self, condition: &Filter<M>) -> Result<()> {
        let fields = condition.local_fields()?;
        let access = M::fields(self.actor);
        for &f in &fields {
            if !self.resource.model_scalar(f)
                || !access.permits(f)
                || self.columns.as_ref().is_some_and(|c| !c.contains(&f))
            {
                return Err(Error::Forbidden);
            }
        }
        self.inputs.require::<M, Site>(&mut self.query, fields);
        self.query = self.query.refine(condition.clone());
        Ok(())
    }

    fn require_parent(&mut self, via: &'static Field) -> Result<()> {
        if !self.resource.readable(via)
            || !M::fields(self.actor).permits(via)
            || self.columns.as_ref().is_some_and(|c| !c.contains(&via))
        {
            return Err(Error::Forbidden);
        }
        self.inputs.require::<M, Site>(&mut self.query, vec![via]);
        Ok(())
    }

    pub(super) async fn for_parent(
        &mut self,
        db: &mut Conn,
        via: &'static Field,
        id: crate::ObjectId,
    ) -> Result<()> {
        self.require_parent(via)?;
        let filter = if self
            .resource
            .parent_key_visible(db, self.actor, via, id)
            .await?
        {
            Filter::eq(via, Value::String(id.to_string()))?
        } else {
            Filter::none()
        };
        self.query = self.query.refine(filter);
        Ok(())
    }

    pub(super) async fn get(self, db: &mut Conn, id: M::Id) -> Result<Value> {
        self.resource
            .projected_get(
                db,
                self.actor,
                &self.query,
                &self.inputs,
                id,
                self.columns.as_deref(),
            )
            .await
    }

    pub(super) async fn get_many(self, db: &mut Conn, ids: &[M::Id]) -> Result<Vec<Option<Value>>> {
        self.resource
            .require_lookup_key(self.actor, self.columns.as_deref())?;
        let (keys, mut results) = keyed_rows(ids);
        let values = self
            .resource
            .read_keys(
                db,
                self.actor,
                &self.query,
                &keys,
                super::nested::KeyAccess::Lookup {
                    inputs: &self.inputs,
                    columns: self.columns.as_deref(),
                },
            )
            .await?;
        for (id, value) in values {
            // Only duplicates need a deep copy of their nested projection.
            results.insert(M::Id::from_object_id(id)?, value, |v| Ok(v.clone()))?;
        }
        Ok(results.items)
    }

    pub(super) async fn one(&self, db: &mut Conn) -> Result<Value> {
        self.single(db, true).await?.ok_or(Error::NotFound)
    }

    pub(super) async fn first(&self, db: &mut Conn) -> Result<Option<Value>> {
        self.single(db, false).await
    }

    async fn single(&self, db: &mut Conn, require_one: bool) -> Result<Option<Value>> {
        self.resource
            .projected_single(
                db,
                self.actor,
                &self.query,
                &self.inputs,
                self.columns.as_deref(),
                require_one,
            )
            .await
    }

    pub(super) async fn visible_rows(
        &self,
        db: &mut Conn,
        bounds: crate::data::Bounds,
    ) -> Result<Vec<Value>> {
        let size = bounds.resource_limit(self.page_size())?;
        let window = crate::data::ListWindow::exact(size, bounds.offset.unwrap_or(0));
        Ok(self.visible_window(db, window).await?.items)
    }

    pub(super) async fn page(&self, db: &mut Conn, request: PageRequest) -> Result<Page<Value>> {
        self.visible_window(db, request.window(self.page_size())?)
            .await
    }

    async fn visible_window(
        &self,
        db: &mut Conn,
        window: crate::data::ListWindow,
    ) -> Result<Page<Value>> {
        self.resource
            .projected_page(
                db,
                self.actor,
                &self.query,
                &self.inputs,
                window,
                self.columns.as_deref(),
            )
            .await
    }

    pub(super) async fn count(&self, db: &mut Conn) -> Result<i64> {
        let Some(rule) = self.inputs.row_rule::<M, Site>() else {
            return self.query.count_on(db).await;
        };
        let base = M::fields(self.actor);
        self.query
            .permitted_count(db, |row| {
                self.inputs
                    .permits(row, &base.with_row(row, self.actor, rule))
            })
            .await
    }

    pub(super) async fn exists(&self, db: &mut Conn) -> Result<bool> {
        let Some(rule) = self.inputs.row_rule::<M, Site>() else {
            return self.query.exists_on(db).await;
        };
        let base = M::fields(self.actor);
        self.query
            .permitted_exists(db, |row| {
                self.inputs
                    .permits(row, &base.with_row(row, self.actor, rule))
            })
            .await
    }
}
