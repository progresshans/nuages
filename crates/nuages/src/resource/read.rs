use serde_json::{Value, json};
use sqlx::SqliteConnection;

use super::{ListView, Policy, Resource};
use crate::{
    Error, Result,
    auth::Actor,
    data::{Filter, Key, Query},
    web::Context,
};

pub(super) struct Visible<M> {
    pub row: M,
    username: Option<String>,
}

impl<M: Policy> Visible<M> {
    pub fn project(&self, resource: &Resource<M>, actor: Option<&Actor>) -> Value {
        let fields = Resource::<M>::access(actor, Some(&self.row));
        let mut out = json!({});
        for field in M::FIELDS {
            if !field.readable || !resource.includes(field) || !fields.permits(field) {
                continue;
            }
            let value = self.row.value(field);
            if field.related.is_empty() {
                out[field.name] = value;
                continue;
            }
            let mut relation = json!({});
            if field.related.contains(&"id") {
                relation["id"] = value;
            }
            if field.related.contains(&"username") {
                relation["username"] = json!(self.username);
            }
            out[field.name] = relation;
        }
        out
    }
}

pub(super) struct Rows<M> {
    pub items: Vec<Visible<M>>,
    pub has_next: bool,
    pub page: u32,
}

impl<M: Policy> Rows<M> {
    pub fn project(&self, resource: &Resource<M>, actor: Option<&Actor>) -> Value {
        let items: Vec<_> = self
            .items
            .iter()
            .map(|item| item.project(resource, actor))
            .collect();
        json!({"items":items,"has_next":self.has_next,"page":self.page})
    }
}

impl<M: Policy> Resource<M> {
    pub(super) async fn one(
        &self,
        conn: &mut SqliteConnection,
        actor: Option<&Actor>,
        id: Key<M>,
    ) -> Result<Visible<M>> {
        let query = self.query(actor)?;
        if let Some(f) = self.relation().filter(|f| f.related.contains(&"username")) {
            let (row, name) = query.get_with(conn, id, f, "username").await?;
            Ok(Visible {
                row,
                username: Some(name),
            })
        } else {
            Ok(Visible {
                row: query.get(conn, id).await?,
                username: None,
            })
        }
    }

    pub(super) async fn rows(
        &self,
        conn: &mut SqliteConnection,
        query: &Query<M>,
        page: u32,
    ) -> Result<Rows<M>> {
        if let Some(f) = self.relation().filter(|f| f.related.contains(&"username")) {
            let result = query
                .page_with(conn, page, self.size, f, "username")
                .await?;
            let items = result
                .items
                .into_iter()
                .map(|(row, name)| Visible {
                    row,
                    username: Some(name),
                })
                .collect();
            Ok(Rows {
                items,
                page,
                has_next: result.has_next,
            })
        } else {
            let result = query.page(conn, page, self.size).await?;
            let items = result
                .items
                .into_iter()
                .map(|row| Visible {
                    row,
                    username: None,
                })
                .collect();
            Ok(Rows {
                items,
                page,
                has_next: result.has_next,
            })
        }
    }

    pub(super) fn filtered(&self, ctx: &Context, admin: bool) -> Result<Query<M>> {
        let mut query = self.query(ctx.actor())?;
        let access = M::fields(ctx.actor());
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
                        query = query.filter(Filter::contains(f, v)?)
                    }
                }
                k if self.flag.is_some_and(|f| f.name == k) => {
                    let f = self.flag.ok_or(Error::Internal)?;
                    if !access.permits(f) {
                        return Err(Error::Forbidden);
                    }
                    match v {
                        "" => {}
                        "true" | "false" => {
                            query = query.filter(Filter::eq(f, Value::Bool(v == "true"))?)
                        }
                        _ => return Err(Error::Invalid("boolean filter")),
                    }
                }
                _ => return Err(Error::Invalid("unsupported list parameter")),
            }
        }
        Ok(query)
    }
}

/// Read operations remain bound to both the registered resource and the current
/// request. A view can add filters, never replace the original scope.
pub struct Objects<'a, M: Policy> {
    resource: &'a Resource<M>,
    ctx: &'a Context,
    extra: Filter<M>,
}

impl<M: Policy> ListView<M> {
    /// Look up a fully authorized, already projected item at most once per request.
    pub async fn get(&mut self, id: Key<M>) -> Result<&Value> {
        let actor = self.ctx.actor();
        let entry = self.items.entry(id.get());
        let result = match entry {
            std::collections::hash_map::Entry::Occupied(hit) => hit.into_mut(),
            std::collections::hash_map::Entry::Vacant(miss) => {
                let mut db = self.ctx.state.pool.acquire().await?;
                let row = self.resource.one(&mut db, actor, id).await?;
                miss.insert(row.project(&self.resource, actor))
            }
        };
        Ok(result)
    }
    pub fn objects(&self) -> Objects<'_, M> {
        Objects {
            resource: &self.resource,
            ctx: &self.ctx,
            extra: Filter::all(),
        }
    }
}

impl<M: Policy> Objects<'_, M> {
    pub fn filter(mut self, extra: Filter<M>) -> Self {
        self.extra = self.extra.and(extra);
        self
    }

    pub async fn page(self, page: u32) -> Result<Value> {
        let query = self.resource.query(self.ctx.actor())?.filter(self.extra);
        let mut db = self.ctx.state.pool.acquire().await?;
        let response = self.resource.rows(&mut db, &query, page).await?;
        Ok(response.project(self.resource, self.ctx.actor()))
    }

    pub async fn count(self) -> Result<i64> {
        let query = self.resource.query(self.ctx.actor())?.filter(self.extra);
        let mut db = self.ctx.state.pool.acquire().await?;
        query.count(&mut db).await
    }
}
