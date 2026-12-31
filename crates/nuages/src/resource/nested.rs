//! Every edge owns a read schema and a policy. The tree is finite and cannot
//! acquire new branches from a request or a model's foreign key metadata.
use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::Arc,
};

use serde_json::Value;

use super::{Policy, RelationView, Resource, listing::Inputs, read::Visible};
use crate::{
    Error, Result,
    app::Registry,
    auth::Actor,
    data::{
        Column, Field, JoinedLeaf, ListWindow, Model, ObjectId, QuerySet, RecordKey, Relation,
        Store,
    },
    db::Conn,
    spec::Fields,
};

pub(super) struct Nested {
    pub(super) via: &'static Field,
    valid: bool,
    child: Arc<dyn Child>,
}

type Batch = BTreeMap<ObjectId, Value>;
type Read<'a, T = Batch> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

#[derive(Clone, Copy, PartialEq)]
enum KeyUse {
    Read,
    Aggregate,
}

// Different columns may target different models and policy sites. Erase
// those types only after checking the typed relation at registration.
trait Child: Any + Send + Sync {
    fn register(
        &self,
        registry: &mut Registry,
        parent: Option<&'static str>,
        writable: bool,
    ) -> Result<()>;
    fn accepts<'a>(
        &'a self,
        conn: &'a mut Conn,
        actor: &'a Actor,
        id: ObjectId,
        locked: bool,
    ) -> Read<'a, bool>;
    fn visible_keys<'a>(
        &'a self,
        conn: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: &'a [ObjectId],
        usage: KeyUse,
    ) -> Read<'a, Vec<ObjectId>>;
    fn projected_key(&self, actor: Option<&Actor>) -> Result<Option<&'static str>>;
    fn contract(&self) -> Fields;
    fn leaf(&self, via: &'static Field, actor: Option<&Actor>) -> Option<JoinedLeaf<'_>>;
    fn read<'a>(
        &'a self,
        conn: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: BTreeSet<ObjectId>,
    ) -> Read<'a>;
}

impl<M: Policy<Site>, Site: 'static> Child for Resource<M, Site> {
    fn register(
        &self,
        registry: &mut Registry,
        parent: Option<&'static str>,
        writable: bool,
    ) -> Result<()> {
        // The response may select only a label, but assigning by id must
        // be allowed by the target model's public schema and policy.
        if writable && !M::field("id")?.readable {
            return Err(Error::Schema(format!(
                "{}: assigning a nested reference requires a public model id",
                self.name
            )));
        }
        self.register_models(registry, true, parent)
    }

    fn accepts<'a>(
        &'a self,
        conn: &'a mut Conn,
        actor: &'a Actor,
        id: ObjectId,
        locked: bool,
    ) -> Read<'a, bool> {
        Box::pin(async move {
            let query = self.target_query(Some(actor))?;
            let Some(row) = Self::find_target(conn, query, id, locked).await? else {
                return Ok(false);
            };
            let access = Self::access(Some(actor), Some(&row));
            Ok(access.permits(M::field("id")?)
                && M::FIELDS
                    .iter()
                    .any(|f| self.readable(f) && access.permits(f)))
        })
    }

    fn visible_keys<'a>(
        &'a self,
        conn: &'a mut Conn,
        actor: Option<&'a Actor>,
        ids: &'a [ObjectId],
        usage: KeyUse,
    ) -> Read<'a, Vec<ObjectId>> {
        Box::pin(async move {
            if ids.is_empty() || self.projected_key(actor)?.is_none() {
                return Ok(Vec::new());
            }
            let key = M::field("id")?;
            let access = M::fields(actor);
            if usage == KeyUse::Aggregate && access.no_aggregate.contains(key.name) {
                return Err(Error::Forbidden);
            }
            let mut query = self.target_query(actor)?;
            if let Some(guard) = super::mask::visibility::<M, Site>(&[key]) {
                query = query.filter_expr(guard);
            }
            let rule =
                super::mask::rule::<M, Site>().filter(|_| super::mask::needs_row::<M, Site>(key));
            let mut visible = Vec::new();
            for batch in ids.chunks(query.key_capacity(conn.dialect(), 0)?) {
                let keys = batch
                    .iter()
                    .copied()
                    .map(M::Id::from_object_id)
                    .collect::<Result<Vec<_>>>()?;
                let selected = query.refine(Column::<M, M::Id>::__new(key).is_in(keys));
                if let Some(rule) = rule {
                    selected
                        .inspect_rows(conn, |row| {
                            let fields = access.with_row(&row, actor, rule);
                            if fields.permits(key)
                                && (usage == KeyUse::Read
                                    || !fields.no_aggregate.contains(key.name))
                            {
                                visible.push(row.id().object_id());
                            }
                        })
                        .await?;
                } else {
                    visible.extend(
                        selected
                            .keys_on(conn)
                            .await?
                            .into_iter()
                            .map(|id| id.object_id()),
                    );
                }
            }
            Ok(visible)
        })
    }

    fn projected_key(&self, actor: Option<&Actor>) -> Result<Option<&'static str>> {
        let key = M::field("id")?;
        Ok((self.readable(key) && M::fields(actor).permits(key)).then(|| self.rules.name(key)))
    }

    fn contract(&self) -> Fields {
        self.description()
    }

    fn leaf(&self, via: &'static Field, actor: Option<&Actor>) -> Option<JoinedLeaf<'_>> {
        let columns = self.read_columns(actor, None)?;
        // Preserve lazy validation for empty parent pages and null keys.
        // If binding fails, the ordinary batch path reports the error
        // exactly when it needs a child.
        let target = self.target_query(actor).ok()?;
        columns.join(via, target, |row| self.selected_value(row, None))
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
            let query = self.target_query(actor)?;
            let keys = ids
                .into_iter()
                .map(M::Id::from_object_id)
                .collect::<Result<Vec<_>>>()?;
            self.read_keys(conn, actor, &query, &keys, KeyAccess::Nested)
                .await
        })
    }
}

// A nested edge knows the key from an already authorized relationship.
// External lookup results are positional, so returning any item also
// confirms the presence of the requested key.
pub(super) enum KeyAccess<'a> {
    Nested,
    Lookup {
        inputs: &'a Inputs<'static>,
        columns: Option<&'a [&'static Field]>,
    },
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) async fn read_keys(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        query: &QuerySet<M>,
        keys: &[M::Id],
        access: KeyAccess<'_>,
    ) -> Result<Batch> {
        let mut values = Batch::new();
        if keys.is_empty() {
            return Ok(values);
        }
        let columns = match access {
            KeyAccess::Nested => None,
            KeyAccess::Lookup { columns, .. } => columns,
        };
        let width = query.page_key_capacity(conn.dialect())?;
        let key = M::field("id")?;
        let id = Column::<M, M::Id>::__new(key);
        let selection = self.read_columns(actor, columns);
        let mut publish = |id, value: Value| {
            if value.as_object().is_some_and(|v| !v.is_empty()) {
                values.insert(id, value);
            }
        };
        for batch in keys.chunks(width) {
            // At most one row per supplied key. User page size must not
            // truncate the batch. Reserve both bound pagination arguments.
            let selected = query.clone().filter_expr(id.is_in(batch.iter().copied()));
            if let Some(selection) = &selection {
                let page = selection
                    .page(conn, &selected, ListWindow::exact(batch.len() as u32, 0))
                    .await?;
                for row in page.items {
                    if matches!(access, KeyAccess::Lookup { .. })
                        && !row.fields.iter().any(|(f, _)| f.kind.is_key())
                    {
                        continue;
                    }
                    publish(row.key.object_id(), self.selected_value(row, columns));
                }
                continue;
            }
            let mut rows = self
                .raw_rows(
                    conn,
                    actor,
                    &selected,
                    ListWindow::exact(batch.len() as u32, 0),
                    columns,
                )
                .await?
                .items;
            if let KeyAccess::Lookup { inputs, .. } = access {
                rows.retain(|item| {
                    item.access.permits(key) && inputs.permits(&item.row, &item.access)
                });
            }
            self.expand(conn, actor, &mut rows, columns).await?;
            for item in rows {
                publish(item.row.id().object_id(), item.select(self, columns));
            }
        }
        Ok(values)
    }

    // Pickers and nested projections must resolve a key in the same
    // scope. The caller checks the projected id and fields for this row.
    pub(super) fn target_query(&self, actor: Option<&Actor>) -> Result<QuerySet<M>> {
        // An embedded reference can expose fewer columns than the target's
        // default listing. It is a key lookup, never a model-ordered list.
        QuerySet::new(self.visibility(actor)?)
            .order_by_expr(crate::data::Order::<M>::new(M::field("id")?, false)?)
            .for_organization(actor.and_then(Actor::selected_organization))
    }

    pub(super) async fn find_target(
        conn: &mut Conn,
        query: QuerySet<M>,
        id: ObjectId,
        locked: bool,
    ) -> Result<Option<M>> {
        let Ok(key) = M::Id::from_object_id(id) else {
            return Ok(None);
        };
        let found = if locked {
            query.get_for_update(conn, key).await
        } else {
            query.get_on(conn, key).await
        };
        match found {
            Ok(row) => Ok(Some(row)),
            Err(Error::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Replace a readable foreign key with a nullable object in responses.
    /// Select a named read schema on the child and declare each additional
    /// level explicitly. For writable references only the scalar key
    /// (`<field>_id` by default) is accepted, checked against the child
    /// scope and id visibility. No child routes or writes are installed.
    /// Pass a plain resource for an id input or apply [`Resource::picker`]
    /// to the child for a searchable choice with the same access rules.
    pub fn nested<T: Policy<ChildSite>, ChildSite: 'static>(
        mut self,
        via: Column<M, impl Relation<T> + Store + 'static>,
        child: impl Into<RelationView<T, ChildSite>>,
    ) -> Self {
        let child = child.into().bind(via, &mut self.pickers);
        self.nested.push(Nested {
            via: via.field(),
            valid: via.references::<T>(),
            child,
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
            let options = self.rules.options(f);
            let writable =
                !self.read_only && (options.writable(f, true) || options.writable(f, false));
            nested.child.register(registry, parent, writable)?;
        }
        Ok(())
    }

    pub(super) async fn nested_allowed(
        &self,
        conn: &mut Conn,
        actor: &Actor,
        via: &Field,
        id: ObjectId,
        locked: bool,
    ) -> Result<bool> {
        match self.nested.iter().find(|nested| nested.via == via) {
            Some(nested) => nested.child.accepts(conn, actor, id, locked).await,
            None => Ok(true),
        }
    }

    pub(super) fn description(&self) -> Fields {
        Fields {
            model: M::FIELDS,
            text_rule: M::text_rule,
            rules: self.rules.clone(),
            projection: self.projection,
            output: None,
            children: Arc::new(self.inlines(false).map(|group| group.contract()).collect()),
            nested: Arc::new(
                self.nested
                    .iter()
                    .map(|n| (n.via.name, n.child.contract()))
                    .collect(),
            ),
        }
    }

    pub(super) fn parent_column<T: Model>(
        &self,
        via: Column<M, impl Relation<T> + Store + 'static>,
    ) -> Result<&'static Field> {
        if !via.references::<T>() || !self.is_nested(via.field()) {
            return Err(Error::Invalid("expected a nested parent reference"));
        }
        Ok(via.field())
    }

    pub(super) async fn parent_key_visible(
        &self,
        db: &mut Conn,
        actor: Option<&Actor>,
        via: &Field,
        id: ObjectId,
    ) -> Result<bool> {
        Ok(!self
            .parent(via)?
            .visible_keys(db, actor, &[id], KeyUse::Read)
            .await?
            .is_empty())
    }

    pub(super) async fn aggregate_parent_keys(
        &self,
        db: &mut Conn,
        actor: Option<&Actor>,
        via: &Field,
        keys: &[ObjectId],
    ) -> Result<Vec<ObjectId>> {
        self.parent(via)?
            .visible_keys(db, actor, keys, KeyUse::Aggregate)
            .await
    }

    // A ranked report cannot authorize the nested edge after pagination:
    // the ordering itself reveals the counts. Reuse the edge's own model,
    // policy and narrowing predicates before comparing any two parents.
    pub(super) fn counted_parent<T: Policy<TargetSite>, TargetSite: 'static>(
        &self,
        actor: Option<&Actor>,
        via: Column<M, impl Relation<T> + Store + 'static>,
    ) -> Result<crate::data::Filter<M>> {
        let child = self.parent(via.field())?;
        let target = (child as &dyn Any)
            .downcast_ref::<Resource<T, TargetSite>>()
            .ok_or(Error::Forbidden)?;
        let key = T::field("id")?;
        if child.projected_key(actor)?.is_none()
            || T::fields(actor).no_aggregate.contains(key.name)
            || super::mask::affects::<T, TargetSite>(key)
            || target.organization.is_some()
        {
            return Err(Error::Forbidden);
        }
        target.target_query(actor)?.referenced_by(via)
    }

    fn parent(&self, via: &Field) -> Result<&dyn Child> {
        self.nested
            .iter()
            .find(|edge| edge.via == via)
            .map(|edge| edge.child.as_ref())
            .ok_or(Error::Invalid("unregistered nested relation"))
    }

    pub(super) fn projected_parent_key(
        &self,
        actor: Option<&Actor>,
        via: &Field,
    ) -> Result<Option<&'static str>> {
        self.parent(via)?.projected_key(actor)
    }

    pub(super) fn is_nested(&self, field: &Field) -> bool {
        self.nested.iter().any(|n| n.via.name == field.name)
    }

    pub(super) fn expands(&self, columns: Option<&[&Field]>) -> bool {
        match columns {
            None => !self.nested.is_empty() || self.has_pickers(),
            Some(fields) => fields
                .iter()
                .any(|f| self.is_nested(f) || self.has_picker(f)),
        }
    }

    // Only a registered, single-valued, fully SQL-scoped edge qualifies.
    // Keep per-row masks, scalar pickers and deeper graphs on the batch path.
    pub(super) fn joined_leaf(
        &self,
        actor: Option<&Actor>,
        columns: Option<&[&Field]>,
    ) -> Option<(JoinedLeaf<'_>, super::FieldAccess<M>)> {
        let mut needed = self
            .nested
            .iter()
            .filter(|edge| columns.is_none_or(|fields| fields.contains(&edge.via)));
        let edge = needed.next()?;
        if needed.next().is_some()
            || !edge.valid
            || !self.readable(edge.via)
            || super::mask::rule::<M, Site>().is_some()
            || self.has_scalar_pickers(columns)
        {
            return None;
        }
        let access = M::fields(actor);
        if !access.permits(edge.via) {
            return None;
        }
        Some((edge.child.leaf(edge.via, actor)?, access))
    }

    pub(super) async fn expand(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        items: &mut [Visible<M>],
        columns: Option<&[&Field]>,
    ) -> Result<()> {
        self.expand_matching(conn, actor, items, |field| {
            columns.is_none_or(|fields| fields.contains(&field))
        })
        .await
    }

    pub(super) async fn expand_matching(
        &self,
        conn: &mut Conn,
        actor: Option<&Actor>,
        items: &mut [Visible<M>],
        needed: impl Fn(&Field) -> bool,
    ) -> Result<()> {
        for nested in &self.nested {
            let field = nested.via;
            if !self.includes(field) || !needed(field) {
                continue;
            }
            let mut ids = BTreeSet::new();
            let mut owners = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if !item.access.permits(field) {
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
        self.expand_pickers(conn, actor, items, needed).await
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
