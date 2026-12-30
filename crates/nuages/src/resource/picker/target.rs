//! Keep target policy and key type together behind each configured column.
use super::{
    Actor, Column, Conn, Error, Field, ObjectId, Policy, RecordKey, Registry, Resource, Result,
};
use crate::data::{Filter, Kind, Order, Page, QuerySet as Query};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::Arc,
};

type Read<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
type Labels = BTreeMap<ObjectId, String>;
type Options = Page<(ObjectId, String)>;

pub(super) enum Check {
    Existing,
    Candidate,
    Assign,
}

pub(super) trait Choices: Send + Sync {
    fn register(
        &self,
        registry: &mut Registry,
        parent: Option<&'static str>,
        nested: bool,
    ) -> Result<()>;
    fn accepts<'a>(
        &'a self,
        db: &'a mut Conn,
        actor: &'a Actor,
        id: ObjectId,
        check: Check,
    ) -> Read<'a, bool>;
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
    pub resource: Arc<Resource<T, Site>>,
    pub label: &'static Field,
    pub eligible: Option<fn(&Actor) -> Filter<T>>,
}

impl<T: Policy<Site>, Site: 'static> Source<T, Site> {
    // The same actor, id and label govern every option in this lookup.
    fn captions<'a>(
        &'a self,
        actor: Option<&'a Actor>,
    ) -> Option<impl Fn(&T) -> Option<String> + 'a> {
        let id = T::field("id").ok()?;
        let visible =
            move |fields: &crate::FieldAccess<T>| fields.permits(self.label) && fields.permits(id);
        let base = T::fields(actor);
        if !visible(&base) {
            return None;
        }
        Some(move |row: &T| {
            if let Some(rule) = crate::resource::mask::rule::<T, Site>()
                && !visible(&base.with_row(row, actor, rule))
            {
                return None;
            }
            match row.value(self.label) {
                Value::String(label) if !label.trim().is_empty() => Some(label),
                _ => None,
            }
        })
    }

    fn candidates(&self, actor: &Actor) -> Result<Query<T>> {
        let query = self.resource.target_query(Some(actor))?;
        match self.eligible {
            Some(eligible) => Ok(query.filter_expr(eligible(actor).resource_scope()?)),
            None => Ok(query),
        }
    }

    async fn find(
        &self,
        db: &mut Conn,
        actor: &Actor,
        id: ObjectId,
        check: Check,
    ) -> Result<Option<String>> {
        let Some(caption) = self.captions(Some(actor)) else {
            return Ok(None);
        };
        let query = match check {
            Check::Existing => self.resource.target_query(Some(actor))?,
            Check::Candidate | Check::Assign => self.candidates(actor)?,
        };
        let lock = !matches!(check, Check::Candidate);
        Ok(Resource::<T, Site>::find_target(db, query, id, lock)
            .await?
            .and_then(|row| caption(&row)))
    }
}

impl<T: Policy<Site>, Site: 'static> Choices for Source<T, Site> {
    fn register(
        &self,
        registry: &mut Registry,
        parent: Option<&'static str>,
        nested: bool,
    ) -> Result<()> {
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
        // A shared target is registered once by the nested edge, including
        // its writable-reference and inherited organization checks.
        if nested {
            Ok(())
        } else {
            self.resource.register_models(registry, true, parent)
        }
    }

    fn accepts<'a>(
        &'a self,
        db: &'a mut Conn,
        actor: &'a Actor,
        id: ObjectId,
        check: Check,
    ) -> Read<'a, bool> {
        Box::pin(async move { Ok(self.find(db, actor, id, check).await?.is_some()) })
    }

    fn labels<'a>(
        &'a self,
        db: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: BTreeSet<ObjectId>,
    ) -> Read<'a, Labels> {
        Box::pin(async move {
            let mut labels = Labels::new();
            let Some(caption) = self.captions(actor) else {
                return Ok(labels);
            };
            let query = self.resource.target_query(actor)?;
            let width = query.page_key_capacity(db.dialect())?;
            let key = Column::<T, T::Id>::__new(T::field("id")?);
            let keys = ids
                .into_iter()
                .map(T::Id::from_object_id)
                .collect::<Result<Vec<_>>>()?;
            for batch in keys.chunks(width) {
                let selected = query.clone().filter_expr(key.is_in(batch.iter().copied()));
                for row in selected.all_on(db).await? {
                    if let Some(label) = caption(&row) {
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
            let Some(caption) = self.captions(Some(actor)) else {
                return Ok(Page {
                    items: vec![],
                    page,
                    has_next: false,
                });
            };
            let mut query = self
                .candidates(actor)?
                .order_by_expr(Order::new(self.label, false)?);
            if !term.is_empty() {
                query = query.filter_expr(Filter::contains(self.label, term)?);
            }
            let rows = query
                .permitted_page(
                    db,
                    crate::data::ListWindow::page(page, self.resource.size)?,
                    &[],
                    caption,
                )
                .await?;
            let mut items = rows
                .items
                .into_iter()
                .map(|((row, _), label)| (row.id().object_id(), label))
                .collect::<Vec<_>>();
            // Keep the current authorized selection even on a different page.
            if let Some(id) = selected
                && !items.iter().any(|(key, _)| *key == id)
                && let Some(label) = self.find(db, actor, id, Check::Candidate).await?
            {
                items.push((id, label));
            }
            Ok(Page {
                items,
                page,
                has_next: rows.has_next,
            })
        })
    }
}
