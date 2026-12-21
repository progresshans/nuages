use std::{collections::BTreeMap, sync::Arc};

use crate::db::Conn;
use serde_json::{Value, json};

use super::{ListView, Policy, Resource, listing::Inputs};
use crate::{
    Error, Result,
    auth::Actor,
    data::{Field, Filter, Query, RecordKey},
    web::Context,
};

pub(super) struct Visible<M> {
    pub row: M,
    username: Option<String>,
    pub(super) nested: BTreeMap<&'static str, Value>,
}

impl<M> Visible<M> {
    fn new(row: M, username: Option<String>) -> Self {
        Self {
            row,
            username,
            nested: BTreeMap::new(),
        }
    }

    pub fn project<Site: 'static>(
        &self,
        resource: &Resource<M, Site>,
        actor: Option<&Actor>,
    ) -> Value
    where
        M: Policy<Site>,
    {
        self.select(resource, actor, None)
    }

    fn select<Site: 'static>(
        &self,
        resource: &Resource<M, Site>,
        actor: Option<&Actor>,
        columns: Option<&[&Field]>,
    ) -> Value
    where
        M: Policy<Site>,
    {
        let fields = Resource::<M, Site>::access(actor, Some(&self.row));
        let mut out = json!({});
        for field in M::FIELDS {
            if !resource.readable(field)
                || !fields.permits(field)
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
            if field.related.is_empty() {
                out[resource.rules.name(field)] = value;
                continue;
            }
            let mut relation = json!({});
            if field.related.contains(&"id") {
                relation["id"] = value;
            }
            if field.related.contains(&"username") {
                relation["username"] = json!(self.username);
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
        actor: Option<&Actor>,
        columns: Option<&[&Field]>,
    ) -> Value
    where
        M: Policy<Site>,
    {
        let items: Vec<_> = self
            .items
            .iter()
            .map(|item| item.select(resource, actor, columns))
            .collect();
        json!({"items":items,"has_next":self.has_next,"page":self.page})
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) async fn one(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        id: M::Id,
    ) -> Result<Visible<M>> {
        let query = self.query(actor)?;
        let mut item = if let Some(f) = self.relation().filter(|f| f.related.contains(&"username"))
        {
            let (row, name) = query.get_with(conn, id, f, "username").await?;
            Visible::new(row, Some(name))
        } else {
            Visible::new(query.get(conn, id).await?, None)
        };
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
        let mut rows = self.raw_rows(conn, query, page, self.size).await?;
        self.expand(conn, actor, &mut rows.items).await?;
        Ok(rows)
    }

    pub(super) async fn raw_rows(
        &self,
        conn: &mut Conn,
        query: &Query<M>,
        page: u32,
        size: u32,
    ) -> Result<Rows<M>> {
        let (items, has_next) =
            if let Some(f) = self.relation().filter(|f| f.related.contains(&"username")) {
                let result = query.page_with(conn, page, size, f, "username").await?;
                (
                    result
                        .items
                        .into_iter()
                        .map(|(row, name)| Visible::new(row, Some(name)))
                        .collect(),
                    result.has_next,
                )
            } else {
                let result = query.page(conn, page, size).await?;
                (
                    result
                        .items
                        .into_iter()
                        .map(|row| Visible::new(row, None))
                        .collect(),
                    result.has_next,
                )
            };
        Ok(Rows {
            items,
            page,
            has_next,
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
        if inputs.is_empty() {
            return self.rows(db, actor, query, page).await;
        }
        let account = self.relation().filter(|f| f.related.contains(&"username"));
        let result = query
            .permitted_page(db, page, self.size, account, |row| {
                let fields = Self::access(actor, Some(row));
                inputs.permits(row, &fields)
            })
            .await?;
        let mut items = result
            .items
            .into_iter()
            .map(|(row, username)| Visible::new(row, username))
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
                miss.insert(row.select(&self.resource, actor, self.admin_columns.as_deref()))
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
        Ok(response.project(&view.resource, actor, view.admin_columns.as_deref()))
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
