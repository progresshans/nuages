use std::{collections::BTreeMap, sync::Arc};

use crate::db::Conn;
use serde_json::{Value, json};

use super::{FieldAccess, ListView, Policy, Resource, listing::Inputs};
use crate::{
    Error, Result,
    auth::Actor,
    data::{Field, Filter, Query, RecordKey},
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
            if !resource.readable(field)
                || !self.access.permits(field)
                || columns.is_some_and(|allowed| !allowed.contains(&field))
            {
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
            let value = self.row.value(field);
            if field.related.is_empty() || value.is_null() {
                out[resource.rules.name(field)] = value;
                continue;
            }
            let mut relation = json!({});
            if field.related.contains(&"id") {
                relation["id"] = value;
            }
            if field.related.contains(&"username") {
                relation["username"] = json!(self.usernames.get(field.name));
            }
            out[resource.rules.name(field)] = relation;
        }
        // Admin::column names actual fields only. A computed value does not
        // implicitly become an admin column, even if all its inputs appear.
        if columns.is_none() {
            resource.rules.compute(&mut out);
        }
        out
    }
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
        json!({"items":items,"has_next":self.has_next,"page":self.page})
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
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
        let shared = M::ROW_ACCESS.is_none().then(|| Arc::new(M::fields(actor)));
        Ok(Rows {
            items: result
                .items
                .into_iter()
                .map(|pair| {
                    let access = shared
                        .clone()
                        .unwrap_or_else(|| Arc::new(Self::access(actor, Some(&pair.0))));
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
        if !inputs.needs_row_check::<M, Site>() {
            return self.rows(db, actor, query, page).await;
        }
        let result = query
            .permitted_page(db, page, self.size, &self.username_joins(), |row| {
                let fields = Self::access(actor, Some(row));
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
                let row = read_on(&self.ctx, self.member.as_deref(), async |db| {
                    resource.one(db, actor, id).await
                })
                .await?;
                miss.insert(row.select(&self.resource, self.admin_columns.as_deref()))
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
        let response = read_on(view, view.member.as_deref(), async |db| {
            view.resource.rows(db, actor, &query, page).await
        })
        .await?;
        Ok(response.project(&view.resource, view.admin_columns.as_deref()))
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
