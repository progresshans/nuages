//! Previews and reductions for each visible parent. A raw foreign key is
//! insufficient: the nested projection must authorize that same key.
use crate::PageRequest;
use std::{collections::HashMap, sync::Arc};

use super::{ResourceQuery, Selection};
use crate::{
    Error, Result,
    data::{
        ChildPreview, Column, Field, KeyedPage, Measures, Model, ObjectId, Page, RecordKey,
        Relation, Store,
    },
    db::Conn,
    resource::{Policy, ReadScope, read::Visible},
};
use serde_json::Value;

impl<M: Policy<Site>, Site: 'static> ResourceQuery<'_, M, Site> {
    /// Return an ordered page with authorized keys for batched child reads.
    /// All parent keys, including individually masked ones, must be visible.
    pub async fn load_page(
        &mut self,
        number: impl Into<PageRequest> + Send,
    ) -> Result<KeyedPage<M, Value>> {
        let (db, selection) = self.prepare().await?;
        selection.load_page(db, number.into()).await
    }

    /// Read a bounded preview per parent, optionally narrowed by a
    /// [crate::data::ReadSchema::preview] from the child model. The
    /// reference must be registered with [crate::Resource::nested]. Hidden
    /// parents, omitted IDs and missing rows all give an empty first page.
    /// Repeated keys share one result. Use a snapshot to compose this with
    /// a parent page and other relations at the same point in time.
    pub async fn prefetch<T: Model>(
        &mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        parents: &[T::Id],
        preview: impl Into<ChildPreview<M>> + Send,
    ) -> Result<HashMap<T::Id, Page<Value>>> {
        let (db, selection) = self.prepare().await?;
        selection
            .prefetch::<T>(db, via, parents, preview.into())
            .await
    }

    /// Reduce visible child rows in SQL by a registered nested parent.
    /// Repeated keys share one entry. Missing parents, invisible parents
    /// and parents with no matching children all map to `None`.
    /// Use a snapshot to compose multiple reads at one point in time.
    pub async fn aggregate_for<T: Model, A: Measures<M>>(
        &mut self,
        via: Column<M, impl Relation<T> + Store + Send + 'static>,
        parents: &[T::Id],
        measures: A,
    ) -> Result<HashMap<T::Id, Option<A::Output>>> {
        let (db, selection) = self.prepare().await?;
        selection
            .aggregate_for::<T, A>(db, via, parents, measures)
            .await
    }
}

impl<M: Policy<Site>, Site: 'static> Selection<'_, M, Site> {
    pub(in crate::resource) async fn load_page(
        &self,
        db: &mut Conn,
        request: PageRequest,
    ) -> Result<KeyedPage<M, Value>> {
        let window = request.window(self.resource.size)?;
        let columns = self.columns.as_deref();
        self.resource.require_lookup_key(self.actor, columns)?;
        if let Some(selection) = self.resource.read_columns(self.actor, columns) {
            let rows = selection.page(db, &self.query, window).await?;
            return Ok(KeyedPage::new(
                rows.map(|row| (row.key, self.resource.selected_value(row, columns))),
            ));
        }
        let key = M::field("id")?;
        let rows = self
            .resource
            .listed(db, self.actor, &self.query, &self.inputs, window, columns)
            .await?;
        let keyed = rows.try_map(|row| {
            if !row.access.permits(key) {
                return Err(Error::Forbidden);
            }
            Ok((row.row.id(), row.select(self.resource, columns)))
        })?;
        Ok(KeyedPage::new(keyed))
    }

    pub(in crate::resource) async fn prefetch<T: Model>(
        mut self,
        db: &mut Conn,
        via: Column<M, impl Relation<T> + Store + 'static>,
        parents: &[T::Id],
        preview: ChildPreview<M>,
    ) -> Result<HashMap<T::Id, Page<Value>>> {
        let via = self.resource.parent_column::<T>(via)?;
        let size = preview.size;
        if size == 0 {
            return Err(Error::Invalid("page"));
        }
        // The nested edge is an authorized input even when the named
        // output omits it. Never widen an admin's original projection.
        self.require_parent(via)?;
        if let Some(names) = preview.fields {
            let mut columns = Vec::with_capacity(names.len());
            for &name in names {
                let field = M::field(name)?;
                if self.resource.readable(field)
                    && self
                        .columns
                        .as_ref()
                        .is_none_or(|allowed| allowed.contains(&field))
                {
                    columns.push(field);
                }
            }
            self.columns = Some(columns);
        }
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
        let Some(id_name) = self.resource.projected_parent_key(self.actor, via)? else {
            return Ok(pages);
        };
        let width = self.query.page_key_capacity(db.dialect())?;
        let keys: Vec<_> = pages.keys().map(|id| id.object_id()).collect();
        for batch in keys.chunks(width) {
            let rows = self.previews(db, via, batch, size).await?;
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
                        .push(item.select(self.resource, self.columns.as_deref()));
                }
            }
        }
        Ok(pages)
    }

    pub(in crate::resource) async fn aggregate_for<T: Model, A: Measures<M>>(
        mut self,
        db: &mut Conn,
        via: Column<M, impl Relation<T> + Store + Send + 'static>,
        parents: &[T::Id],
        measures: A,
    ) -> Result<HashMap<T::Id, Option<A::Output>>> {
        let field = self.resource.parent_column::<T>(via)?;
        self.require_parent(field)?;
        if M::fields(self.actor).no_aggregate.contains(field.name) {
            return Err(Error::Forbidden);
        }
        // The grouping edge has its own authorization above. Ordinary
        // metric inputs still pass through the scalar aggregate checks.
        let bound = self.bind(&measures)?;
        let mut totals = parents
            .iter()
            .map(|&id| (id, None))
            .collect::<HashMap<_, _>>();
        let ids: Vec<_> = totals.keys().map(|id| id.object_id()).collect();
        let allowed = self
            .resource
            .aggregate_parent_keys(db, self.actor, field, &ids)
            .await?;
        if allowed.is_empty() {
            return Ok(totals);
        }
        let group = crate::data::Groups::<M, _, _>::from_keys(&self.query, via);
        let width = group.parent_batch_width(db.dialect(), &bound)?;
        for batch in allowed.chunks(width) {
            let query = self.query.for_parent_keys(field, batch);
            for (key, result) in group.read_on(&query, db, &bound).await? {
                let id = T::Id::from_object_id(
                    serde_json::from_value(key.json()).map_err(|_| Error::Storage)?,
                )?;
                *totals.get_mut(&id).ok_or(Error::Storage)? = Some(result);
            }
        }
        Ok(totals)
    }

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
        // Keep the grouping edge for the nested parent's visibility check.
        // Other omitted relations cannot contribute to the response.
        let needed = |field: &Field| {
            field == via
                || self
                    .columns
                    .as_ref()
                    .is_none_or(|columns| columns.contains(&field))
        };
        let mut usernames = self.resource.username_joins(None);
        usernames.retain(|(field, _)| needed(field));
        self.query
            .parent_rows(db, via, keys, &usernames, limit, |pair| {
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
            })
            .await?;
        self.resource
            .expand_matching(db, self.actor, &mut rows, needed)
            .await?;
        Ok(rows)
    }
}

impl<M: Model, V> KeyedPage<M, V> {
    /// Combine a public parent key, its current item and a bounded child
    /// preview into a named item. The child scope checks visibility before
    /// the callback. Fields removed by the row mask stay omitted.
    pub async fn attach_preview<C: Model, U>(
        self,
        mut children: impl ReadScope<C>,
        via: Column<C, impl Relation<M> + Store + 'static>,
        preview: impl Into<ChildPreview<C>> + Send,
        mut combine: impl FnMut(M::Id, V, Page<Value>) -> Result<U>,
    ) -> Result<KeyedPage<M, U>> {
        let mut pages = children.prefetch(via, self.keys(), preview).await?;
        self.try_map(|key, row| combine(key, row, pages.remove(&key).ok_or(Error::Storage)?))
    }

    /// Attach a bounded preview and a reduction over all visible children.
    /// An absent or hidden group yields `None`. A visible SQL NULL can be
    /// `Some(None)`. Use the same snapshot for every contributing read.
    pub async fn attach_summary<C: Model, A: Measures<C>, U>(
        self,
        mut children: impl ReadScope<C>,
        via: Column<C, impl Relation<M> + Store + Send + 'static>,
        preview: impl Into<ChildPreview<C>> + Send,
        measures: A,
        mut combine: impl FnMut(M::Id, V, Page<Value>, Option<A::Output>) -> Result<U>,
    ) -> Result<KeyedPage<M, U>> {
        let mut pages = children.prefetch(via, self.keys(), preview).await?;
        let mut totals = children.aggregate_for(via, self.keys(), measures).await?;
        self.try_map(|key, row| {
            combine(
                key,
                row,
                pages.remove(&key).ok_or(Error::Storage)?,
                totals.remove(&key).ok_or(Error::Storage)?,
            )
        })
    }

    /// Attach a bounded child page per visible parent, including any nested
    /// resources of the child. The source must register a nested reference
    /// back to this model. It independently checks each key's visibility.
    pub async fn prefetch<C: Model>(
        self,
        children: impl ReadScope<C>,
        via: Column<C, impl Relation<M> + Store + 'static>,
        preview: impl Into<ChildPreview<C>> + Send,
    ) -> Result<KeyedPage<M, (V, Page<Value>)>> {
        self.attach_preview(children, via, preview, |_, parent, items| {
            Ok((parent, items))
        })
        .await
    }

    /// Pair previews with a reduction over all matching children, not just
    /// the preview. An invisible or empty group has no aggregate. A visible
    /// group with a SQL NULL result retains its own optional output.
    pub async fn prefetch_with<C: Model, A: Measures<C>>(
        self,
        children: impl ReadScope<C>,
        via: Column<C, impl Relation<M> + Store + Send + 'static>,
        preview: impl Into<ChildPreview<C>> + Send,
        measures: A,
    ) -> Result<KeyedPage<M, (V, (Page<Value>, Option<A::Output>))>> {
        self.attach_summary(
            children,
            via,
            preview,
            measures,
            |_, parent, items, total| Ok((parent, (items, total))),
        )
        .await
    }
}
