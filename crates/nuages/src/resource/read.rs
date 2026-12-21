use std::collections::BTreeMap;

use crate::db::Conn;
use serde_json::{Value, json};

use super::{ListView, Policy, Resource};
use crate::{
    Error, Result,
    auth::Actor,
    data::{Filter, Query, RecordKey},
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
        let fields = Resource::<M, Site>::access(actor, Some(&self.row));
        let mut out = json!({});
        for field in M::FIELDS {
            if !resource.readable(field) || !fields.permits(field) {
                continue;
            }
            if resource.is_nested(field) {
                // Never fall back to the FK when the related row is hidden.
                out[resource.rules.name(field)] =
                    self.nested.get(field.name).cloned().unwrap_or(Value::Null);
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
        resource.rules.compute(&mut out);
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
    ) -> Value
    where
        M: Policy<Site>,
    {
        let items: Vec<_> = self
            .items
            .iter()
            .map(|item| item.project(resource, actor))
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

    pub(super) fn filtered(
        &self,
        ctx: &Context,
        admin: bool,
    ) -> Result<(Query<M>, Vec<&'static crate::data::Field>)> {
        let mut query = self.query(ctx.actor())?;
        let access = M::fields(ctx.actor());
        let mut inputs = Vec::new();
        for (key, value) in &ctx.query {
            let v = value.as_str().ok_or(Error::Invalid("query value"))?;
            match key.as_str() {
                "page" => {}
                "result" if admin => {}
                "q" if self.search.is_some() => {
                    let f = self.search.ok_or(Error::Internal)?;
                    if !access.permits(f) {
                        return Err(Error::Forbidden);
                    }
                    if !v.is_empty() {
                        inputs.push(f);
                        query = query.filter(Filter::contains(f, v)?)
                    }
                }
                k if self.flag.is_some_and(|f| self.rules.name(f) == k) => {
                    let f = self.flag.ok_or(Error::Internal)?;
                    if !access.permits(f) {
                        return Err(Error::Forbidden);
                    }
                    match v {
                        "" => {}
                        "true" | "false" => {
                            inputs.push(f);
                            query = query.filter(Filter::eq(f, Value::Bool(v == "true"))?)
                        }
                        _ => return Err(Error::Invalid("boolean filter")),
                    }
                }
                _ => return Err(Error::Invalid("unsupported list parameter")),
            }
        }
        Ok((query, inputs))
    }

    pub(super) async fn listed(
        &self,
        db: &mut Conn,
        actor: Option<&Actor>,
        query: &Query<M>,
        inputs: &[&crate::data::Field],
        page: u32,
    ) -> Result<Rows<M>> {
        if inputs.is_empty() {
            return self.rows(db, actor, query, page).await;
        }
        let account = self.relation().filter(|f| f.related.contains(&"username"));
        let result = query
            .permitted_page(db, page, self.size, account, |row| {
                let fields = Self::access(actor, Some(row));
                inputs.iter().all(|f| fields.permits(f))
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
    resource: &'a Resource<M, Site>,
    ctx: &'a Context,
    member: Option<&'a MemberSnapshot>,
    extra: Filter<M>,
}

impl<M: Policy<Site>, Site: 'static> ListView<M, Site> {
    pub(crate) async fn authorize(&mut self) -> Result<()> {
        let tx = self
            .resource
            .member_snapshot(&mut self.ctx, false)
            .await?
            .ok_or(Error::Forbidden)?;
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
                miss.insert(row.project(&self.resource, actor))
            }
        };
        Ok(result)
    }
    pub fn objects(&self) -> Objects<'_, M, Site> {
        Objects {
            resource: &self.resource,
            ctx: &self.ctx,
            member: self.member.as_deref(),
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
        let query = self.resource.query(self.ctx.actor())?.filter(self.extra);
        let response = read_on(self.ctx, self.member, async |db| {
            self.resource.rows(db, self.ctx.actor(), &query, page).await
        })
        .await?;
        Ok(response.project(self.resource, self.ctx.actor()))
    }

    pub async fn count(self) -> Result<i64> {
        let query = self.resource.query(self.ctx.actor())?.filter(self.extra);
        read_on(self.ctx, self.member, async |db| query.count(db).await).await
    }
}
