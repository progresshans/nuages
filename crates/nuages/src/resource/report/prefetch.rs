//! A preview for each visible parent in a report. Never publish a stored
//! foreign key when the configured nested projection hides the target.
use std::{collections::HashMap, sync::Arc};

use super::{ResourceQuery, Selection};
use crate::{
    Error, Result,
    data::{Column, Field, Model, ObjectId, Page, RecordKey, Relation, Store},
    db::Conn,
    resource::{Policy, read::Visible},
};
use serde_json::Value;

impl<M: Policy<Site>, Site: 'static> ResourceQuery<'_, M, Site> {
    /// Read the first `size` projected matches per parent in batches. The
    /// reference must be registered with [crate::Resource::nested]. Hidden
    /// parents, omitted IDs and missing rows all give an empty first page.
    /// Repeated keys share one result. Use a snapshot to compose this with
    /// a parent page and other relations at the same point in time.
    pub async fn prefetch<T: Model>(
        &mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        parents: &[T::Id],
        size: u32,
    ) -> Result<HashMap<T::Id, Page<Value>>> {
        if !via.references::<T>() || !self.resource.is_nested(via.field()) {
            return Err(Error::Invalid("expected a nested parent reference"));
        }
        if size == 0 {
            return Err(Error::Invalid("page"));
        }
        let (db, mut selection) = self.prepare().await?;
        let via = via.field();
        selection.require_parent(via)?;
        let mut pages = parents
            .iter()
            .map(|&id| {
                (
                    id,
                    Page {
                        items: Vec::new(),
                        page: 1,
                        has_next: false,
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        let Some(id_name) = selection
            .resource
            .projected_parent_key(selection.actor, via)?
        else {
            return Ok(pages);
        };
        let width = selection.query.page_key_capacity(db.dialect())?;
        let keys: Vec<_> = pages.keys().map(|id| id.object_id()).collect();
        for batch in keys.chunks(width) {
            let rows = selection.previews(db, via, batch, size).await?;
            for item in rows {
                // Expansion checked the parent's scope and row mask. Only
                // use a key the caller could read from the projected object.
                let Some(key) = item.nested.get(via.name).and_then(|v| v.get(id_name)) else {
                    continue;
                };
                let id = T::Id::from_object_id(
                    serde_json::from_value(key.clone()).map_err(|_| Error::Storage)?,
                )?;
                let page = pages.get_mut(&id).ok_or(Error::Storage)?;
                if page.items.len() == size as usize {
                    page.has_next = true;
                } else {
                    page.items
                        .push(item.select(selection.resource, selection.columns.as_deref()));
                }
            }
        }
        Ok(pages)
    }
}

impl<M: Policy<Site>, Site: 'static> Selection<'_, M, Site> {
    async fn previews(
        &self,
        db: &mut Conn,
        via: &'static Field,
        keys: &[ObjectId],
        size: u32,
    ) -> Result<Vec<Visible<M>>> {
        let mut rows = Vec::new();
        let mut counts = HashMap::<ObjectId, usize>::new();
        let base = Arc::new(M::fields(self.actor));
        // Windowing depends on the requested inputs. Returned records still
        // need the complete field mask even with a SQL limit per parent.
        let limit = self.inputs.row_rule::<M, Site>().is_none().then_some(size);
        let rule = crate::resource::mask::rule::<M, Site>();
        self.query
            .parent_rows(
                db,
                via,
                keys,
                &self.resource.username_joins(),
                limit,
                |pair| {
                    let access = match rule {
                        Some(rule) => Arc::new(base.with_row(&pair.0, self.actor, rule)),
                        None => base.clone(),
                    };
                    if !self.inputs.permits(&pair.0, &access) {
                        return Ok(());
                    }
                    let parent =
                        serde_json::from_value(pair.0.value(via)).map_err(|_| Error::Storage)?;
                    let count = counts.entry(parent).or_default();
                    if *count <= size as usize {
                        rows.push(Visible::new(pair, access));
                        *count += 1;
                    }
                    Ok(())
                },
            )
            .await?;
        self.resource.expand(db, self.actor, &mut rows).await?;
        Ok(rows)
    }
}
