//! Every edge owns a read schema and a policy. The tree is finite and cannot
//! acquire new branches from a request or a model's foreign key metadata.
use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::Arc,
};

use serde_json::Value;

use super::{Policy, Resource, read::Visible};
use crate::{
    Error, Result,
    app::Registry,
    auth::Actor,
    data::{Column, Field, ObjectId, Query, RecordKey, Relation, Store},
    db::Conn,
    spec::Fields,
};

pub(super) struct Nested {
    via: &'static Field,
    valid: bool,
    child: Box<dyn Child>,
}

type Batch = BTreeMap<ObjectId, Value>;
type Read<'a> = Pin<Box<dyn Future<Output = Result<Batch>> + Send + 'a>>;

// Different columns may target different models and policy sites. Erase
// those types only after checking the typed relation at registration.
trait Child: Send + Sync {
    fn register(&self, registry: &mut Registry, parent: Option<&'static str>) -> Result<()>;
    fn contract(&self) -> Fields;
    fn read<'a>(
        &'a self,
        conn: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: BTreeSet<ObjectId>,
    ) -> Read<'a>;
}

impl<M: Policy<Site>, Site: 'static> Child for Resource<M, Site> {
    fn register(&self, registry: &mut Registry, parent: Option<&'static str>) -> Result<()> {
        self.register_models(registry, true, parent)
    }

    fn contract(&self) -> Fields {
        self.description()
    }

    fn read<'a>(
        &'a self,
        conn: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: BTreeSet<ObjectId>,
    ) -> Read<'a> {
        Box::pin(async move {
            // An internal lookup does not require the id to be publicly
            // readable. Order and page bounds belong to the caller's list.
            let query = Query::new(self.visibility(actor))
                .for_organization(actor.and_then(Actor::selected_organization))?;
            let width = query.page_key_capacity(conn.dialect())?;
            let id = Column::<M, M::Id>::__new(M::field("id")?);
            let keys = ids
                .into_iter()
                .map(M::Id::from_object_id)
                .collect::<Result<Vec<_>>>()?;
            let mut rows = Vec::with_capacity(keys.len());
            for batch in keys.chunks(width) {
                let selected = query.clone().filter(id.is_in(batch.iter().copied()));
                rows.extend(
                    self.raw_rows(conn, &selected, 1, batch.len() as u32)
                        .await?
                        .items,
                );
            }
            self.expand(conn, actor, &mut rows).await?;
            let mut values = Batch::new();
            for item in rows {
                let value = item.project(self, actor);
                if value.as_object().is_some_and(|v| !v.is_empty()) {
                    values.insert(item.row.id().object_id(), value);
                }
            }
            Ok(values)
        })
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Replace a readable foreign key with a nullable object in responses.
    /// Select a named read schema on the child and declare each additional
    /// level explicitly. A writable resource must mark the key read-only.
    /// No child routes or nested writes are installed.
    pub fn nested<T: Policy<ChildSite>, ChildSite: 'static>(
        mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        child: Resource<T, ChildSite>,
    ) -> Self {
        self.nested.push(Nested {
            via: via.field(),
            valid: via.references::<T>(),
            child: Box::new(child),
        });
        self
    }

    pub(super) fn register_nested(
        &self,
        registry: &mut Registry,
        parent: Option<&'static str>,
    ) -> Result<()> {
        let mut seen = BTreeSet::new();
        for nested in &self.nested {
            let f = nested.via;
            let fail =
                |message: &str| Error::Schema(format!("{}.{}: {message}", self.name, f.name));
            if !nested.valid
                || !self.rules.options(f).readable(f)
                || f.from_actor
                || !f.related.is_empty()
            {
                return Err(fail("nested reads require a readable model reference"));
            }
            if !seen.insert(f.name) {
                return Err(fail("duplicate nested read"));
            }
            if !self.read_only
                && (self.rules.options(f).writable(f, true)
                    || self.rules.options(f).writable(f, false))
            {
                return Err(fail("mark the reference read_only before nesting it"));
            }
            nested.child.register(registry, parent)?;
        }
        Ok(())
    }

    pub(super) fn description(&self) -> Fields {
        Fields {
            model: M::FIELDS,
            rules: self.rules.clone(),
            projection: self.projection,
            nested: Arc::new(
                self.nested
                    .iter()
                    .map(|n| (n.via.name, n.child.contract()))
                    .collect(),
            ),
        }
    }

    pub(super) fn is_nested(&self, field: &Field) -> bool {
        self.nested.iter().any(|n| n.via.name == field.name)
    }

    pub(super) async fn expand(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        items: &mut [Visible<M>],
    ) -> Result<()> {
        for nested in &self.nested {
            let field = nested.via;
            if !self.includes(field) {
                continue;
            }
            let mut ids = BTreeSet::new();
            let mut owners = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if !Self::access(actor, Some(&item.row)).permits(field) {
                    continue;
                }
                let value = item.row.value(field);
                if value.is_null() {
                    continue;
                }
                let id: ObjectId = serde_json::from_value(value).map_err(|_| Error::Storage)?;
                ids.insert(id);
                owners.push((index, id));
            }
            if ids.is_empty() {
                continue;
            }
            let values = nested.child.read(conn, actor, ids).await?;
            for (index, id) in owners {
                if let Some(value) = values.get(&id) {
                    items[index].nested.insert(field.name, value.clone());
                }
            }
        }
        self.expand_pickers(conn, actor, items).await
    }
}

// Automatic HTML cells show only projected values. App templates still get
// the original object for a custom layout.
pub(super) fn display(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::String(
            fields
                .values()
                .map(display)
                .filter_map(|field| match field {
                    Value::Null => None,
                    Value::String(s) => Some(s),
                    other => Some(other.to_string()),
                })
                .collect::<Vec<_>>()
                .join(" · "),
        ),
        other => other.clone(),
    }
}
