use std::{collections::BTreeMap, sync::Arc};

use crate::db::Conn;
use serde_json::{Value, json};

use super::{FieldAccess, ListView, Policy, Resource, listing::Inputs};
use crate::{
    Error, Result,
    auth::Actor,
    data::{Field, Filter, Query, ReadColumns, RecordKey, SelectedRow},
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
    fn new(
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

    pub fn project<Site: 'static>(&self, resource: &Resource<M, Site>) -> Value
    where
        M: Policy<Site>,
    {
        self.select(resource, None)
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

pub(super) struct Rows<M> {
    pub items: Vec<Visible<M>>,
    pub has_next: bool,
    pub page: u32,
}

impl<M> Rows<M> {
    pub fn project<Site: 'static>(
        &self,
        resource: &Resource<M, Site>,
        columns: Option<&[&Field]>,
    ) -> Value
    where
        M: Policy<Site>,
    {
        let items: Vec<_> = self
            .items
            .iter()
            .map(|item| item.select(resource, columns))
            .collect();
        page_value(items, self.has_next, self.page)
    }
}

fn page_value(items: Vec<Value>, has_next: bool, page: u32) -> Value {
    let mut response = json!({"has_next":has_next,"page":page});
    response["items"] = Value::Array(items);
    response
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    fn projects(&self, field: &Field, fields: &FieldAccess<M>, columns: Option<&[&Field]>) -> bool {
        self.readable(field)
            && fields.permits(field)
            && columns.is_none_or(|allowed| allowed.contains(&field))
    }

    // A row callback can use *any* column. Pickers and nested references
    // need their own visibility checks before the response can be composed.
    pub(super) fn read_columns(
        &self,
        actor: Option<&Actor>,
        columns: Option<&[&Field]>,
    ) -> Option<ReadColumns<M>> {
        if !self.read_only
            || M::ROW_ACCESS.is_some()
            || !self.nested.is_empty()
            || !self.pickers().is_empty()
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

    pub(super) async fn projected_get(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &Query<M>,
        inputs: &Inputs<'_>,
        id: M::Id,
        columns: Option<&[&Field]>,
    ) -> Result<Value> {
        if let Some(selection) = self.read_columns(actor, columns) {
            return Ok(self.selected_value(selection.get(conn, query, id).await?, columns));
        }
        let item = self.one_matching(conn, actor, query, id).await?;
        if inputs.row_rule::<M, Site>().is_some() && !inputs.permits(&item.row, &item.access) {
            return Err(Error::NotFound);
        }
        Ok(item.select(self, columns))
    }

    pub(super) async fn projected_page(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &Query<M>,
        inputs: &Inputs<'_>,
        page: u32,
        columns: Option<&[&Field]>,
    ) -> Result<Value> {
        if let Some(selection) = self.read_columns(actor, columns) {
            let rows = selection.page(conn, query, page, self.size).await?;
            let items = rows
                .items
                .into_iter()
                .map(|row| self.selected_value(row, columns))
                .collect();
            return Ok(page_value(items, rows.has_next, page));
        }
        let rows = self.listed(conn, actor, query, inputs, page).await?;
        Ok(rows.project(self, columns))
    }

    // The public account key is already stored on the model. Only join
    // the username columns the selected read schema actually requests.
    fn username_joins(&self) -> Vec<(&'static Field, &'static str)> {
        M::FIELDS
            .iter()
            .filter(|f| self.readable(f) && f.related.contains(&"username"))
            .map(|f| (f, "username"))
            .collect()
    }

    pub(super) async fn one(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        id: M::Id,
    ) -> Result<Visible<M>> {
        self.one_matching(conn, actor, &self.query(actor)?, id)
            .await
    }

    pub(super) async fn one_matching(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &Query<M>,
        id: M::Id,
    ) -> Result<Visible<M>> {
        let pair = query.get_with(conn, id, &self.username_joins()).await?;
        let access = Self::access(actor, Some(&pair.0));
        let mut item = Visible::new(pair, Arc::new(access));
        self.expand(conn, actor, std::slice::from_mut(&mut item))
            .await?;
        Ok(item)
    }

    pub(super) async fn rows(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &Query<M>,
        page: u32,
    ) -> Result<Rows<M>> {
        let mut rows = self.raw_rows(conn, actor, query, page, self.size).await?;
        self.expand(conn, actor, &mut rows.items).await?;
        Ok(rows)
    }

    pub(super) async fn raw_rows(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &Query<M>,
        page: u32,
        size: u32,
    ) -> Result<Rows<M>> {
        let result = query
            .page_with(conn, page, size, &self.username_joins())
            .await?;
        let shared = Arc::new(M::fields(actor));
        Ok(Rows {
            items: result
                .items
                .into_iter()
                .map(|pair| {
                    let access = match M::ROW_ACCESS {
                        Some(rule) => Arc::new(shared.with_row(&pair.0, actor, rule)),
                        None => shared.clone(),
                    };
                    Visible::new(pair, access)
                })
                .collect(),
            page,
            has_next: result.has_next,
        })
    }

    pub(super) async fn listed(
        &self,
        db: &mut Conn,
        actor: Option<&Actor>,
        query: &Query<M>,
        inputs: &Inputs<'_>,
        page: u32,
    ) -> Result<Rows<M>> {
        let Some(rule) = inputs.row_rule::<M, Site>() else {
            return self.rows(db, actor, query, page).await;
        };
        let base = M::fields(actor);
        let result = query
            .permitted_page(db, page, self.size, &self.username_joins(), |row| {
                let fields = base.with_row(row, actor, rule);
                inputs.permits(row, &fields).then_some(fields)
            })
            .await?;
        let mut items = result
            .items
            .into_iter()
            .map(|(pair, access)| Visible::new(pair, Arc::new(access)))
            .collect::<Vec<_>>();
        self.expand(db, actor, &mut items).await?;
        Ok(Rows {
            items,
            has_next: result.has_next,
            page,
        })
    }
}

// Keep the role check and all subsequent list queries in the same view.
// Concurrent page/count calls serialize on this request's connection.
pub(super) type MemberSnapshot = tokio::sync::Mutex<crate::data::Transaction>;

async fn read_on<T>(
    ctx: &Context,
    member: Option<&MemberSnapshot>,
    read: impl AsyncFnOnce(&mut Conn) -> Result<T>,
) -> Result<T> {
    if let Some(snapshot) = member {
        let mut tx = snapshot.lock().await;
        read(tx.connection_mut()).await
    } else {
        let mut db = ctx.state.pool.acquire().await?;
        read(&mut db).await
    }
}

/// Read operations remain bound to both the registered resource and the current
/// request. A view can add filters, never replace the original scope.
pub struct Objects<'a, M: Policy<Site>, Site = ()> {
    view: &'a ListView<M, Site>,
    extra: Filter<M>,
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
                let item = read_on(&self.ctx, self.member.as_deref(), async |db| {
                    resource
                        .projected_get(
                            db,
                            actor,
                            &resource.query(actor)?,
                            &Inputs::default(),
                            id,
                            columns,
                        )
                        .await
                })
                .await?;
                miss.insert(item)
            }
        };
        Ok(result)
    }
    pub fn objects(&self) -> Objects<'_, M, Site> {
        Objects {
            view: self,
            extra: Filter::all(),
        }
    }
}

impl<M: Policy<Site>, Site: 'static> Objects<'_, M, Site> {
    pub fn filter(mut self, extra: Filter<M>) -> Self {
        self.extra = self.extra.and(extra);
        self
    }

    pub async fn page(self, page: u32) -> Result<Value> {
        let view = self.view;
        let actor = view.actor();
        let query = view.resource.query(actor)?.filter(self.extra);
        read_on(view, view.member.as_deref(), async |db| {
            view.resource
                .projected_page(
                    db,
                    actor,
                    &query,
                    &Inputs::default(),
                    page,
                    view.admin_columns.as_deref(),
                )
                .await
        })
        .await
    }

    pub async fn count(self) -> Result<i64> {
        let view = self.view;
        let query = view.resource.query(view.actor())?.filter(self.extra);
        read_on(view, view.member.as_deref(), async |db| {
            query.count(db).await
        })
        .await
    }
}
