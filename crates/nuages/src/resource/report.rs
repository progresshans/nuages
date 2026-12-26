//! Read a mounted resource on the caller's connection. This does not construct
//! an HTTP request and never hands a caller the unprojected model.
use super::{Field, Filter, Model, Policy, Query, Resource, listing::Inputs};
use crate::{Error, Result, auth::Actor, data::Transaction};
use serde_json::Value;
use std::sync::Arc;

/// A single read through the named resource's projection and policy.
/// Obtain this from [Transaction::resource] or an authenticated [crate::Command].
pub struct ResourceQuery<'a, M, Site = ()> {
    tx: &'a mut Transaction,
    resource: Arc<Resource<M, Site>>,
    actor: Option<Arc<Actor>>,
    organization: Option<String>,
    extra: Filter<M>,
}

impl Transaction {
    /// Use an application-selected mount name, e.g. `"board.cards"`. Plain
    /// transactions read as anonymous. Commands use the account checked when
    /// the current transaction began. No direct storage access is granted.
    pub fn resource<M: Policy>(&mut self, name: &str) -> Result<ResourceQuery<'_, M>> {
        self.resource_for::<M, ()>(name)
    }

    /// Select the application's marker when it implements Policy<Site>.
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
        if resource.api.is_none() && resource.pages.is_none() && resource.admin.is_none() {
            return Err(Error::Forbidden);
        }
        Ok(ResourceQuery {
            resource,
            actor: self.reader.clone(),
            tx: self,
            organization: None,
            extra: Filter::all(),
        })
    }
}

struct Selection<M> {
    query: Query<M>,
    inputs: Inputs<'static>,
    columns: Option<Vec<&'static Field>>,
}

impl<M: Policy<Site>, Site: 'static> ResourceQuery<'_, M, Site> {
    /// Apply an additional condition on visible, local scalar columns.
    /// Put private business conditions in the registered scope instead.
    pub fn filter(mut self, predicate: Filter<M>) -> Self {
        self.extra = self.extra.and(predicate);
        self
    }

    /// Select a candidate for a scoped resource. Its registered membership
    /// check still runs on this connection and cannot switch an active scope.
    pub fn in_organization(mut self, key: impl ToString) -> Self {
        self.organization = Some(key.to_string());
        self
    }

    async fn prepare(&mut self) -> Result<Selection<M>> {
        let resource = &self.resource;
        if let Some(org) = &resource.organization {
            let key = self
                .organization
                .take()
                .or_else(|| self.tx.organization().map(|(_, id)| id.to_string()))
                .ok_or(Error::Forbidden)?;
            let actor = self.actor.as_mut().ok_or(Error::LoginRequired)?;
            org.admit(self.tx, Arc::make_mut(actor), &key).await?;
        } else if self.organization.is_some() {
            return Err(Error::Forbidden);
        }
        let actor = self.actor.as_deref();
        let columns = if resource.pages.is_none() && resource.api.is_none() {
            if !resource.admin_allows(actor) {
                return Err(Error::Forbidden);
            }
            Some(resource.columns(actor, true))
        } else {
            None
        };
        let fields = self.extra.local_fields()?;
        let allowed = M::fields(actor);
        for field in &fields {
            if !resource.readable(field)
                || !allowed.permits(field)
                || columns.as_ref().is_some_and(|c| !c.contains(field))
                || resource.is_nested(field)
                || resource.has_picker(field)
                || (!field.related.is_empty() && !field.related.contains(&"id"))
            {
                return Err(Error::Forbidden);
            }
        }
        Ok(Selection {
            query: resource.query(actor)?.filter(self.extra.clone()),
            inputs: Inputs::requiring(fields),
            columns,
        })
    }

    /// Return the projected record. Hidden and missing records both yield NotFound.
    pub async fn get(mut self, id: M::Id) -> Result<Value> {
        let selected = self.prepare().await?;
        let actor = self.actor.as_deref();
        let item = self
            .resource
            .one_matching(self.tx.connection_mut(), actor, &selected.query, id)
            .await?;
        if !selected.inputs.is_empty()
            && !selected.inputs.permits(
                &item.row,
                &Resource::<M, Site>::access(actor, Some(&item.row)),
            )
        {
            return Err(Error::NotFound);
        }
        Ok(item.select(&self.resource, actor, selected.columns.as_deref()))
    }

    /// Same ordering, page size, field visibility and envelope as the list.
    pub async fn page(mut self, number: u32) -> Result<Value> {
        let selected = self.prepare().await?;
        let actor = self.actor.as_deref();
        let rows = self
            .resource
            .listed(
                self.tx.connection_mut(),
                actor,
                &selected.query,
                &selected.inputs,
                number,
            )
            .await?;
        Ok(rows.project(&self.resource, actor, selected.columns.as_deref()))
    }

    /// Count visible matches. If a row policy can hide a filtered column,
    /// exclude those matches before counting as well as before pagination.
    pub async fn count(mut self) -> Result<i64> {
        let selected = self.prepare().await?;
        let db = self.tx.connection_mut();
        if selected.inputs.is_empty() {
            return selected.query.count(db).await;
        }
        let actor = self.actor.as_deref();
        selected
            .query
            .permitted_count(db, |row| {
                selected
                    .inputs
                    .permits(row, &Resource::<M, Site>::access(actor, Some(row)))
            })
            .await
    }
}
