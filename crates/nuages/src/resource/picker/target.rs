//! Keep target policy and key type together behind each configured column.
use super::{
    Actor, Column, Conn, Error, Field, ObjectId, Policy, RecordKey, Registry, Resource, Result,
};
use crate::data::{Filter, Kind, Order, Page, Query};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
};

type Read<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
type Labels = BTreeMap<ObjectId, String>;
type Options = Page<(ObjectId, String)>;

pub(super) trait Choices: Send + Sync {
    fn register(&self, registry: &mut Registry, parent: Option<&'static str>) -> Result<()>;
    fn accepts<'a>(&'a self, db: &'a mut Conn, actor: &'a Actor, id: ObjectId) -> Read<'a, bool>;
    fn labels<'a>(
        &'a self,
        db: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: BTreeSet<ObjectId>,
    ) -> Read<'a, Labels>;
    fn page<'a>(
        &'a self,
        db: &'a mut Conn,
        actor: &'a Actor,
        term: &'a str,
        page: u32,
        selected: Option<ObjectId>,
    ) -> Read<'a, Options>;
}

pub(super) struct Source<T, Site> {
    pub resource: Resource<T, Site>,
    pub label: &'static Field,
}

impl<T: Policy<Site>, Site: 'static> Source<T, Site> {
    fn visible(&self, actor: Option<&Actor>, row: Option<&T>) -> bool {
        let fields = Resource::<T, Site>::access(actor, row);
        fields.permits(self.label) && T::field("id").is_ok_and(|f| fields.permits(f))
    }

    fn caption(&self, actor: Option<&Actor>, row: &T) -> Option<String> {
        if self.visible(actor, Some(row))
            && let Value::String(label) = row.value(self.label)
            && !label.trim().is_empty()
        {
            Some(label)
        } else {
            None
        }
    }

    fn query(&self, actor: Option<&Actor>) -> Result<Query<T>> {
        Query::new(self.resource.visibility(actor))
            .for_organization(actor.and_then(Actor::selected_organization))
    }

    async fn find(
        &self,
        db: &mut Conn,
        actor: &Actor,
        id: ObjectId,
        lock: bool,
    ) -> Result<Option<String>> {
        if !self.visible(Some(actor), None) {
            return Ok(None);
        }
        let Ok(key) = T::Id::from_object_id(id) else {
            return Ok(None);
        };
        let query = self.query(Some(actor))?;
        let found = if lock {
            query.get_for_update(db, key).await
        } else {
            query.get(db, key).await
        };
        match found {
            Ok(row) => Ok(self.caption(Some(actor), &row)),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl<T: Policy<Site>, Site: 'static> Choices for Source<T, Site> {
    fn register(&self, registry: &mut Registry, parent: Option<&'static str>) -> Result<()> {
        if !T::field(self.label.name).is_ok_and(|field| field == self.label)
            || self.label.kind != Kind::Text
            || !self.resource.readable(T::field("id")?)
            || !self.resource.readable(self.label)
        {
            return Err(Error::Schema(format!(
                "{}: select a readable id and text label for relation choices",
                T::NAME
            )));
        }
        self.resource.register_models(registry, true, parent)
    }

    fn accepts<'a>(&'a self, db: &'a mut Conn, actor: &'a Actor, id: ObjectId) -> Read<'a, bool> {
        Box::pin(async move { Ok(self.find(db, actor, id, true).await?.is_some()) })
    }

    fn labels<'a>(
        &'a self,
        db: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: BTreeSet<ObjectId>,
    ) -> Read<'a, Labels> {
        Box::pin(async move {
            let mut labels = Labels::new();
            if !self.visible(actor, None) {
                return Ok(labels);
            }
            let query = self.query(actor)?;
            let width = query.page_key_capacity(db.dialect())?;
            let key = Column::<T, T::Id>::__new(T::field("id")?);
            let keys = ids
                .into_iter()
                .map(T::Id::from_object_id)
                .collect::<Result<Vec<_>>>()?;
            for batch in keys.chunks(width) {
                let selected = query.clone().filter(key.is_in(batch.iter().copied()));
                for row in selected.all(db).await? {
                    if let Some(label) = self.caption(actor, &row) {
                        labels.insert(row.id().object_id(), label);
                    }
                }
            }
            Ok(labels)
        })
    }

    fn page<'a>(
        &'a self,
        db: &'a mut Conn,
        actor: &'a Actor,
        term: &'a str,
        page: u32,
        selected: Option<ObjectId>,
    ) -> Read<'a, Options> {
        Box::pin(async move {
            if !self.visible(Some(actor), None) {
                return Ok(Page {
                    items: vec![],
                    has_next: false,
                });
            }
            let mut query = self
                .query(Some(actor))?
                .order_by(Order::new(self.label, false)?);
            if !term.is_empty() {
                query = query.filter(Filter::contains(self.label, term)?);
            }
            let rows = query
                .permitted_page(db, page, self.resource.size, None, |row| {
                    self.caption(Some(actor), row).is_some()
                })
                .await?;
            let mut items = rows
                .items
                .into_iter()
                .filter_map(|(row, _)| {
                    self.caption(Some(actor), &row)
                        .map(|label| (row.id().object_id(), label))
                })
                .collect::<Vec<_>>();
            // Keep the current authorized selection even on a different page.
            if let Some(id) = selected
                && !items.iter().any(|(key, _)| *key == id)
                && let Some(label) = self.find(db, actor, id, false).await?
            {
                items.push((id, label));
            }
            Ok(Page {
                items,
                has_next: rows.has_next,
            })
        })
    }
}
