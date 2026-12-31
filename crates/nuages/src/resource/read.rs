use crate::PageRequest;
use crate::data::lookup;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use super::{
    Order, mask,
    report::{ReadMode, Selection},
};
use crate::db::Conn;
use serde_json::{Value, json};

use super::{FieldAccess, ListView, Policy, Resource, listing::Inputs};
use crate::{
    Error, Result,
    auth::Actor,
    data::{
        ChildPreview, Column, CursorKey, CursorPage, Field, Filter, Groups, KeyedPage, ListWindow,
        Measures, Model, ObjectId, Page, QuerySet, ReadColumns, RecordKey, Relation, SelectedRow,
        Selection as Columns, Store,
    },
    web::Context,
};

pub(super) struct Visible<M> {
    pub row: M,
    // Bound to this read, never reused by a later request or mutation.
    pub(super) access: Arc<FieldAccess<M>>,
    usernames: BTreeMap<&'static str, String>,
    pub(super) nested: BTreeMap<&'static str, Value>,
}

impl<M> Visible<M> {
    pub(super) fn new(
        (row, usernames): (M, BTreeMap<&'static str, String>),
        access: Arc<FieldAccess<M>>,
    ) -> Self {
        Self {
            row,
            access,
            usernames,
            nested: BTreeMap::new(),
        }
    }

    pub(super) fn select<Site: 'static>(
        &self,
        resource: &Resource<M, Site>,
        columns: Option<&[&Field]>,
    ) -> Value
    where
        M: Policy<Site>,
    {
        let mut out = json!({});
        for field in M::FIELDS {
            if !resource.projects(field, &self.access, columns) {
                continue;
            }
            if resource.is_nested(field) {
                // Never fall back to the FK when the related row is hidden.
                out[resource.rules.name(field)] =
                    self.nested.get(field.name).cloned().unwrap_or(Value::Null);
                continue;
            }
            if resource.has_picker(field) && !self.nested.contains_key(field.name) {
                // Hidden targets must not expose their stored key, including
                // through a computed field or an application-owned list.
                if field.nullable {
                    out[resource.rules.name(field)] = Value::Null;
                }
                continue;
            }
            out[resource.rules.name(field)] =
                display_value(field, self.row.value(field), &self.usernames);
        }
        // Admin::column names actual fields only. A computed value does not
        // implicitly become an admin column, even if all its inputs appear.
        if columns.is_none() {
            resource.rules.compute(&mut out);
        }
        out
    }
}

fn display_value(field: &Field, value: Value, usernames: &BTreeMap<&'static str, String>) -> Value {
    if field.related.is_empty() || value.is_null() {
        return value;
    }
    let mut relation = json!({});
    if field.related.contains(&"id") {
        relation["id"] = value;
    }
    if field.related.contains(&"username") {
        relation["username"] = json!(usernames.get(field.name));
    }
    relation
}

pub(super) type Rows<M> = Page<Visible<M>>;

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    fn projects(&self, field: &Field, fields: &FieldAccess<M>, columns: Option<&[&Field]>) -> bool {
        self.readable(field)
            && fields.permits(field)
            && columns.is_none_or(|allowed| allowed.contains(&field))
    }

    // A row callback can use *any* column. Only references included in
    // the output need their own visibility and rendering work.
    pub(super) fn read_columns(
        &self,
        actor: Option<&Actor>,
        columns: Option<&[&Field]>,
    ) -> Option<ReadColumns<M>> {
        if (!self.read_only && columns.is_none())
            || mask::rule::<M, Site>().is_some()
            || self.expands(columns)
        {
            return None;
        }
        let access = M::fields(actor);
        ReadColumns::new(|field| self.projects(field, &access, columns))
    }

    pub(super) fn selected_value(&self, item: SelectedRow<M>, columns: Option<&[&Field]>) -> Value {
        let mut out = json!({});
        for (field, value) in item.fields {
            out[self.rules.name(field)] = display_value(field, value, &item.usernames);
        }
        if columns.is_none() {
            self.rules.compute(&mut out);
        }
        out
    }

    // Keyed projections and positional batches require the caller to
    // see the key. Internal joins use a separate selection path.
    pub(super) fn require_lookup_key(
        &self,
        actor: Option<&Actor>,
        columns: Option<&[&Field]>,
    ) -> Result<()> {
        let key = M::field("id")?;
        if !self.projects(key, &M::fields(actor), columns) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    pub(super) async fn projected_get(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        inputs: &Inputs<'_>,
        id: M::Id,
        columns: Option<&[&Field]>,
    ) -> Result<Value> {
        self.require_lookup_key(actor, columns)?;
        if let Some(selection) = self.read_columns(actor, columns) {
            return Ok(self.selected_value(selection.get(conn, query, id).await?, columns));
        }
        let item = self
            .one_matching(conn, actor, query, id, Some(inputs), columns)
            .await?;
        Ok(item.select(self, columns))
    }

    pub(super) async fn projected_single(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        inputs: &Inputs<'_>,
        columns: Option<&[&Field]>,
        require_one: bool,
    ) -> Result<Option<Value>> {
        if let Some(selection) = self.read_columns(actor, columns) {
            let row = if require_one {
                Some(
                    selection
                        .page(conn, query, ListWindow::page(1, 1)?)
                        .await?
                        .exactly_one()?,
                )
            } else {
                selection.first(conn, query).await?
            };
            return Ok(row.map(|row| self.selected_value(row, columns)));
        }

        // A row rule may hide a filter or sort input. Test admission against
        // the policy, independently of which fields the output includes.
        let base = M::fields(actor);
        let mut joins = self.username_joins(columns);
        joins.retain(|(field, _)| base.permits(field));
        let admit = |row: &M| {
            let fields = mask::rule::<M, Site>().map(|rule| base.with_row(row, actor, rule));
            inputs
                .permits(row, fields.as_ref().unwrap_or(&base))
                .then_some(fields)
        };
        // The lookahead is a permitted parent, never a raw row. Reject
        // duplicates before expanding any nested references or pickers.
        let matched = if require_one {
            Some(
                query
                    .permitted_page(conn, ListWindow::page(1, 1)?, &joins, admit)
                    .await?
                    .exactly_one()?,
            )
        } else {
            query.permitted_first(conn, &joins, admit).await?
        };
        let Some((pair, access)) = matched else {
            return Ok(None);
        };
        let mut item = Visible::new(pair, Arc::new(access.unwrap_or(base)));
        self.expand(conn, actor, std::slice::from_mut(&mut item), columns)
            .await?;
        Ok(Some(item.select(self, columns)))
    }

    pub(super) async fn projected_page(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        inputs: &Inputs<'_>,
        window: ListWindow,
        columns: Option<&[&Field]>,
    ) -> Result<Page<Value>> {
        if window.size == 0 {
            return Ok(Page::exact_range(Vec::new()));
        }
        if let Some(selection) = self.read_columns(actor, columns) {
            let rows = selection.page(conn, query, window).await?;
            return Ok(rows.map(|row| self.selected_value(row, columns)));
        }
        let rows = self
            .listed(conn, actor, query, inputs, window, columns)
            .await?;
        Ok(rows.map(|row| row.select(self, columns)))
    }

    // The public account key is already stored on the model. Only join
    // the username columns the selected read schema actually requests.
    pub(super) fn username_joins(
        &self,
        columns: Option<&[&Field]>,
    ) -> Vec<(&'static Field, &'static str)> {
        M::FIELDS
            .iter()
            .filter(|f| {
                self.readable(f)
                    && f.related.contains(&"username")
                    && columns.is_none_or(|selected| selected.contains(f))
            })
            .map(|f| (f, "username"))
            .collect()
    }

    pub(super) async fn one(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        id: M::Id,
    ) -> Result<Visible<M>> {
        self.one_matching(
            conn,
            actor,
            &self.key_query(actor)?,
            id,
            Some(&Inputs::default()),
            None,
        )
        .await
    }

    // The server already knows the key of the row it just wrote. Return
    // the permitted fields even when the new state hides that key.
    pub(super) async fn after_write(
        &self,
        conn: &mut Conn,
        actor: &Actor,
        id: M::Id,
        columns: Option<&[&Field]>,
    ) -> Result<Value> {
        let actor = Some(actor);
        let query = self.key_query(actor)?;
        if let Some(selection) = self.read_columns(actor, columns) {
            return Ok(self.selected_value(selection.get(conn, &query, id).await?, columns));
        }
        let item = self
            .one_matching(conn, actor, &query, id, None, columns)
            .await?;
        Ok(item.select(self, columns))
    }

    async fn one_matching(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        id: M::Id,
        lookup: Option<&Inputs<'_>>,
        columns: Option<&[&Field]>,
    ) -> Result<Visible<M>> {
        let joined = if lookup.is_some() {
            self.joined_rows(
                conn,
                actor,
                query,
                Some(id),
                ListWindow::exact(1, 0),
                columns,
            )
            .await?
        } else {
            None
        };
        let expand = joined.is_none();
        let mut item = if let Some(page) = joined {
            page.exactly_one()?
        } else {
            let pair = query
                .get_with(conn, id, &self.username_joins(columns))
                .await?;
            let access = Self::access(actor, Some(&pair.0));
            Visible::new(pair, Arc::new(access))
        };
        // Matching a hidden ID would disclose the association.
        if let Some(inputs) = lookup
            && (!item.access.permits(M::field("id")?) || !inputs.permits(&item.row, &item.access))
        {
            return Err(Error::NotFound);
        }
        if expand {
            self.expand(conn, actor, std::slice::from_mut(&mut item), columns)
                .await?;
        }
        Ok(item)
    }

    async fn joined_rows(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        id: Option<M::Id>,
        window: ListWindow,
        columns: Option<&[&Field]>,
    ) -> Result<Option<Rows<M>>> {
        let Some((leaf, access)) = self.joined_leaf(actor, columns) else {
            return Ok(None);
        };
        let access = Arc::new(access);
        let rows = leaf
            .read(conn, query, &self.username_joins(columns), id, window)
            .await?;
        Ok(rows.map(|page| {
            page.map(|(pair, child)| {
                let mut item = Visible::new(pair, access.clone());
                if let Some(value) = child {
                    item.nested.insert(leaf.via.name, value);
                }
                item
            })
        }))
    }

    pub(super) async fn raw_rows(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        window: ListWindow,
        columns: Option<&[&Field]>,
    ) -> Result<Rows<M>> {
        let result = query
            .page_with(conn, window, &self.username_joins(columns))
            .await?;
        let shared = Arc::new(M::fields(actor));
        Ok(Rows {
            items: result
                .items
                .into_iter()
                .map(|pair| {
                    let access = match mask::rule::<M, Site>() {
                        Some(rule) => Arc::new(shared.with_row(&pair.0, actor, rule)),
                        None => shared.clone(),
                    };
                    Visible::new(pair, access)
                })
                .collect(),
            page: window.number,
            has_next: result.has_next,
        })
    }

    pub(super) async fn listed(
        &self,
        db: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        inputs: &Inputs<'_>,
        window: ListWindow,
        columns: Option<&[&Field]>,
    ) -> Result<Rows<M>> {
        let Some(rule) = inputs.row_rule::<M, Site>() else {
            if let Some(rows) = self
                .joined_rows(db, actor, query, None, window, columns)
                .await?
            {
                return Ok(rows);
            }
            let mut rows = self.raw_rows(db, actor, query, window, columns).await?;
            self.expand(db, actor, &mut rows.items, columns).await?;
            return Ok(rows);
        };
        let base = M::fields(actor);
        let result = query
            .permitted_page(db, window, &self.username_joins(columns), |row| {
                let fields = base.with_row(row, actor, rule);
                inputs.permits(row, &fields).then_some(fields)
            })
            .await?;
        let mut items = result
            .items
            .into_iter()
            .map(|(pair, access)| Visible::new(pair, Arc::new(access)))
            .collect::<Vec<_>>();
        self.expand(db, actor, &mut items, columns).await?;
        Ok(Rows {
            items,
            has_next: result.has_next,
            page: window.number,
        })
    }
}

// Keep the role check and all subsequent list queries in the same view.
// Concurrent page/count calls serialize on this request's connection.
pub(super) type MemberSnapshot = tokio::sync::Mutex<crate::data::Transaction>;

async fn read_on<T>(
    ctx: &Context,
    member: Option<&MemberSnapshot>,
    snapshot: bool,
    read: impl AsyncFnOnce(&mut Conn) -> Result<T>,
) -> Result<T> {
    if let Some(snapshot) = member {
        // This snapshot was established separately during route admission.
        // Switching back inside an atomic model operation would lose its view.
        crate::data::current::independent()?;
        let mut tx = snapshot.lock().await;
        read(tx.connection_mut()).await
    } else if snapshot {
        let mut tx = ctx
            .state
            .transaction_for(crate::db::TxMode::Snapshot, None)
            .await?;
        let result = read(tx.connection_mut()).await?;
        tx.commit().await?;
        Ok(result)
    } else {
        let mut db = ctx.state.pool.acquire().await?;
        read(&mut db).await
    }
}

/// Read operations remain bound to both the registered resource and the current
/// request. A view can add filters, never replace the original scope.
pub type Objects<'a, M, Site = ()> = QuerySet<M, RequestSource<'a, M, Site>, Value>;

#[doc(hidden)]
pub struct RequestSource<'a, M: Policy<Site>, Site> {
    view: &'a ListView<M, Site>,
    extra: Filter<M>,
    narrow: Option<Filter<M>>,
    parents: Vec<(&'static Field, ObjectId)>,
    order: Vec<Order<M>>,
}

impl<M: Policy<Site>, Site: 'static> ListView<M, Site> {
    pub(super) fn new(ctx: Context, resource: Arc<Resource<M, Site>>) -> Self {
        Self {
            ctx,
            resource,
            member: None,
            items: Default::default(),
            admin_columns: None,
        }
    }

    pub(crate) async fn authorize(&mut self, admin: bool) -> Result<()> {
        let tx = self
            .resource
            .member_snapshot(&mut self.ctx, admin)
            .await?
            .ok_or(Error::Forbidden)?;
        self.admin_columns = admin.then(|| self.resource.columns(self.ctx.actor(), true));
        self.member = Some(Box::new(MemberSnapshot::new(tx)));
        Ok(())
    }

    /// Look up a fully authorized, already projected item at most once per request.
    pub async fn get(&mut self, id: M::Id) -> Result<&Value> {
        let actor = self.ctx.actor();
        let entry = self.items.entry(id.object_id());
        let result = match entry {
            std::collections::hash_map::Entry::Occupied(hit) => hit.into_mut(),
            std::collections::hash_map::Entry::Vacant(miss) => {
                let resource = &self.resource;
                let columns = self.admin_columns.as_deref();
                let item = read_on(
                    &self.ctx,
                    self.member.as_deref(),
                    resource.expands(columns),
                    async |db| {
                        resource
                            .projected_get(
                                db,
                                actor,
                                &resource.key_query(actor)?,
                                &Inputs::default(),
                                id,
                                columns,
                            )
                            .await
                    },
                )
                .await?;
                miss.insert(item)
            }
        };
        Ok(result)
    }
    pub fn objects(&self) -> Objects<'_, M, Site> {
        Objects::from_source(RequestSource {
            view: self,
            extra: Filter::all(),
            narrow: None,
            parents: Vec::new(),
            order: Vec::new(),
        })
    }
}

impl<M: Policy<Site>, Site: 'static> Objects<'_, M, Site> {
    /// Filter on local, projected columns. See [Self::narrow] for a fixed
    /// application condition on a key omitted from a named view.
    #[must_use]
    pub fn filter_expr(mut self, extra: impl Into<Filter<M>>) -> Self {
        self.source.extra = self.source.extra.and(extra.into());
        self
    }

    crate::data::column_selectors!(M);

    /// Reuse the same request, parent checks, restrictions and order.
    pub fn branch(&self) -> Self {
        Self::from_source(RequestSource {
            view: self.source.view,
            extra: self.source.extra.clone(),
            narrow: self.source.narrow.clone(),
            parents: self.source.parents.clone(),
            order: self.source.order.clone(),
        })
    }

    pub fn refine(&self, extra: Filter<M>) -> Self {
        self.branch().filter_expr(extra)
    }

    /// Add an app-defined constraint such as the parent key of this route.
    /// May use model-readable columns omitted by the view's projection.
    /// The actor, row and admin column restrictions still apply.
    #[must_use]
    pub fn narrow(mut self, condition: Filter<M>) -> Self {
        self.source.narrow = Some(match self.source.narrow {
            Some(prior) => prior.and(condition),
            None => condition,
        });
        self
    }

    /// Restrict a named child list to a nested reference, such as comments on
    /// a published article. Both the parent's scope and its projected key are
    /// checked on the same connection before reading any children.
    pub fn for_parent<T: Model>(
        mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        id: impl RecordKey<T>,
    ) -> Result<Self> {
        let field = self.source.view.resource.parent_column::<T>(via)?;
        self.source.parents.push((field, id.object_id()));
        Ok(self)
    }

    fn snapshot(&self) -> bool {
        let resource = &self.source.view.resource;
        mask::rule::<M, Site>().is_some() || !resource.nested.is_empty() || resource.has_pickers()
    }

    async fn prepare(&self, db: &mut Conn, mode: ReadMode) -> Result<Selection<'_, M, Site>> {
        let mut selected = Selection::new(
            &self.source.view.resource,
            self.source.view.actor(),
            &self.source.extra,
            &self.source.order,
            mode,
            self.source.view.admin_columns.clone(),
        )?;
        if let Some(condition) = &self.source.narrow {
            selected.narrow(condition)?;
        }
        for &(field, id) in &self.source.parents {
            selected.for_parent(db, field, id).await?;
        }
        Ok(selected)
    }

    async fn read<T>(
        &self,
        operation: impl AsyncFnOnce(Selection<'_, M, Site>, &mut Conn) -> Result<T>,
    ) -> Result<T> {
        self.read_for(ReadMode::Collection, operation).await
    }

    async fn read_for<T>(
        &self,
        mode: ReadMode,
        operation: impl AsyncFnOnce(Selection<'_, M, Site>, &mut Conn) -> Result<T>,
    ) -> Result<T> {
        read_on(
            self.source.view,
            self.source.view.member.as_deref(),
            self.snapshot(),
            async |db| operation(self.prepare(db, mode).await?, db).await,
        )
        .await
    }

    /// Return an ordered page with authorized keys for batched child reads.
    /// All parent keys, including individually masked ones, must be visible.
    pub async fn load_page(
        &self,
        number: impl Into<PageRequest> + Send,
    ) -> Result<KeyedPage<M, Value>> {
        let number = number.into();
        self.read(async |selected, db| selected.load_page(db, number).await)
            .await
    }

    /// Page an authorized staff report by a visible related count, with
    /// matching parents retained even when the count is zero. Both models
    /// require compatible unscoped admin access on the same request. Only
    /// row-independent inputs can participate in the SQL ranking.
    pub async fn rank_by_count<C, R, ChildSite, S>(
        &self,
        count: super::RelatedCount<C, R, ChildSite>,
        select: impl FnOnce(&M::Columns) -> S,
        page: impl Into<PageRequest> + Send,
    ) -> Result<Page<(S::Output, i64)>>
    where
        M: crate::data::HasColumns,
        C: Policy<ChildSite>,
        ChildSite: 'static,
        R: Relation<M> + Store + 'static,
        S: Columns<M>,
    {
        let view = self.source.view;
        if view.admin_columns.is_none() {
            return Err(Error::Forbidden);
        }
        let columns = select(M::cols());
        crate::data::current::independent()?;
        let member = view.member.as_ref().ok_or(Error::Forbidden)?;
        let mut tx = member.lock().await;
        let parents = self
            .prepare(tx.connection_mut(), ReadMode::Collection)
            .await?;
        parents
            .rank_by_count(&mut tx, count, columns, page.into())
            .await
    }

    pub(super) async fn project_values<S: Columns<M>>(
        &self,
        columns: S,
        distinct: bool,
        window: super::scope::ValueWindow,
    ) -> Result<Page<S::Output>> {
        self.read_for(window.mode(), async |selected, db| {
            selected.project_values(db, columns, distinct, window).await
        })
        .await
    }

    pub(super) async fn project_cardinality<S: Columns<M>>(
        &self,
        columns: S,
        distinct: bool,
        probe: bool,
    ) -> Result<i64> {
        self.read(async |selected, db| {
            selected
                .project_cardinality(db, columns, distinct, probe)
                .await
        })
        .await
    }

    pub(super) async fn project_cursor<S: Columns<M>>(
        &self,
        columns: S,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<S::Output>> {
        self.read(async |selected, db| selected.project_cursor(db, columns, key, after).await)
            .await
    }

    crate::data::aggregate_selector!(pub for M);

    /// Reduce this view's selection, including parent and admin restrictions.
    /// Every metric input must be visible and permitted for aggregation.
    pub async fn aggregate_expr<A: Measures<M>>(&self, measures: A) -> Result<A::Output> {
        self.read(async |selected, db| selected.aggregate(db, measures).await)
            .await
    }

    pub(super) async fn groups<K: Columns<M>, A: Measures<M>>(
        &self,
        group: Groups<M, K, (), A>,
        page: Option<PageRequest>,
    ) -> Result<Page<(K::Output, A::Output)>> {
        self.read(async |selected, db| selected.groups(db, group, page).await)
            .await
    }

    /// Read the visible items positionally, on one request snapshot even
    /// when the keys require multiple batches. See [crate::ResourceQuery::get_many].
    pub async fn get_many(&self, ids: &[M::Id]) -> Result<Vec<Option<Value>>> {
        read_on(
            self.source.view,
            self.source.view.member.as_deref(),
            true,
            async |db| {
                self.prepare(db, ReadMode::Keys)
                    .await?
                    .get_many(db, ids)
                    .await
            },
        )
        .await
    }

    pub(super) async fn project_many<S: Columns<M>, V: Send>(
        &self,
        columns: S,
        distinct: bool,
        ids: &[M::Id],
        build: fn(S::Output) -> V,
    ) -> Result<Vec<Option<V>>> {
        read_on(
            self.source.view,
            self.source.view.member.as_deref(),
            true,
            async |db| {
                self.prepare(db, ReadMode::Keys)
                    .await?
                    .project_many(db, columns, distinct, ids, build)
                    .await
            },
        )
        .await
    }

    /// Get one preview per nested parent on this request's snapshot.
    /// See [crate::ResourceQuery::prefetch].
    pub async fn prefetch<T: Model>(
        &self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        parents: &[T::Id],
        preview: impl Into<ChildPreview<M>> + Send,
    ) -> Result<HashMap<T::Id, Page<Value>>> {
        let preview = preview.into();
        self.read(async move |selection, db| {
            selection.prefetch::<T>(db, via, parents, preview).await
        })
        .await
    }

    /// Group this request's permitted rows by visible nested parent.
    /// See [crate::ResourceQuery::aggregate_for].
    pub async fn aggregate_for<T: Model, A: Measures<M>>(
        &self,
        via: Column<M, impl Relation<T> + Store + Send + 'static>,
        parents: &[T::Id],
        measures: A,
    ) -> Result<HashMap<T::Id, Option<A::Output>>> {
        self.read(async |selection, db| {
            selection
                .aggregate_for::<T, A>(db, via, parents, measures)
                .await
        })
        .await
    }

    /// Unlike the request's cached ListView::get, this checks all added predicates.
    /// Lists keep one position for each key, with hidden or missing rows absent.
    pub async fn get<K: lookup::Keys<M>>(&self, keys: K) -> Result<lookup::Rows<M, K, Value>> {
        lookup::read!(self, keys, M, Value)
    }

    async fn get_one(&self, id: M::Id) -> Result<Value> {
        self.read_for(ReadMode::Keys, async |selected, db| {
            selected.get(db, id).await
        })
        .await
    }

    /// Require exactly one visible match, retaining this view's projection,
    /// parent restrictions and any additional predicates.
    pub async fn one(&self) -> Result<Value> {
        self.read(async |selected, db| selected.one(db).await).await
    }

    /// Return the first visible projection in the current order, or None.
    /// Filtering, row access and parent restrictions match [Self::page].
    pub async fn first(&self) -> Result<Option<Value>> {
        self.read(async |selected, db| selected.first(db).await)
            .await
    }

    pub(super) async fn visible_rows(&self, bounds: crate::data::Bounds) -> Result<Vec<Value>> {
        self.read(async |selected, db| selected.visible_rows(db, bounds).await)
            .await
    }

    pub async fn page(&self, page: impl Into<PageRequest> + Send) -> Result<Page<Value>> {
        let page = page.into();
        self.read(async |selected, db| selected.page(db, page).await)
            .await
    }

    /// Read a forward page with the same scope and projection as [Self::page].
    /// Sort values and the tie-breaking key are visible in the signed token.
    /// See [crate::ResourceQuery::cursor_page].
    pub async fn cursor_page(
        &self,
        key: &CursorKey,
        after: Option<&str>,
    ) -> Result<CursorPage<Value>> {
        self.read(async |selected, db| selected.cursor_page(db, key, after).await)
            .await
    }

    pub async fn count(&self) -> Result<i64> {
        self.read(async |selected, db| selected.count(db).await)
            .await
    }

    pub async fn exists(&self) -> Result<bool> {
        self.read(async |selected, db| selected.exists(db).await)
            .await
    }
}
