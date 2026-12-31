//! A write override owns one authorized transaction until it hands the
//! receipt back. The application does not receive a commit handle.
use std::{pin::Pin, sync::Arc};

use super::{Assignment, Model, Policy, Resource};
use crate::{
    Error, Result, Values,
    auth::Actor,
    data::{ObjectId, QuerySet, RecordKey, Revision, Transaction},
};

type Handler<M> = Box<
    dyn Fn(WriteView<M>) -> Pin<Box<dyn Future<Output = Result<Saved<M>>> + Send>> + Send + Sync,
>;

pub(super) struct Writers<M> {
    create: Option<Handler<M>>,
    edit: Option<Handler<M>>,
    duplicate: bool,
    pub(super) notify_create: bool,
    pub(super) notify_edit: bool,
}

impl<M> Default for Writers<M> {
    fn default() -> Self {
        Self {
            create: None,
            edit: None,
            duplicate: false,
            notify_create: false,
            notify_edit: false,
        }
    }
}

/// One bound write. Only the selected inputs are available, under their
/// public names. The policy, session and any expected version have already
/// been checked on the same connection. Use the supplied view for all
/// reads and writes. Opening an independent connection or performing
/// ambient model operations here fails before pool acquisition.
pub struct WriteView<M> {
    tx: Transaction,
    actor: Actor,
    input: Values,
    previous: Values,
    changes: Vec<Assignment<M>>,
    update: Option<(QuerySet<M>, ObjectId, Option<Revision>)>,
    request: Arc<()>,
}

/// Proof of the one permitted mutation. Returning it allows the runtime to
/// record effects, project the response and commit. Dropping it rolls back.
#[must_use]
pub struct Saved<M> {
    tx: Transaction,
    row: M,
    request: Arc<()>,
}

impl<M: Model> Saved<M> {
    /// The saved key is available for application checks before commit.
    pub fn id(&self) -> M::Id {
        self.row.id()
    }
}

impl<M: Model> WriteView<M> {
    pub fn actor(&self) -> &Actor {
        &self.actor
    }
    /// Normalized input, excluding server assignments and confirmation fields.
    pub fn input(&self) -> &Values {
        &self.input
    }
    /// Values from the locked row for readable, bound update fields, under
    /// the same names as [Self::input]. A NULL value is present as JSON null.
    /// Omits references, write-only fields, omitted inputs and extra controls.
    /// Empty for creates. Reading these values issues no additional query.
    pub fn previous(&self) -> &Values {
        &self.previous
    }
    /// None when creating. On updates this is the key of the locked row.
    pub fn id(&self) -> Option<ObjectId> {
        self.update.as_ref().map(|(_, id, _)| *id)
    }
    pub fn expected(&self) -> Option<Revision> {
        self.update.as_ref().and_then(|(_, _, v)| *v)
    }

    // Expose only these storage-only operations. A &mut Transaction would
    // allow an application to swap in a different unit of work or scope.
    pub async fn insert<T: Model>(&mut self, changes: Vec<Assignment<T>>) -> Result<T> {
        self.tx.insert(changes).await
    }
    /// Resolve a storage-only key in the same authorized transaction as
    /// [Self::save]. The returned flag is true only for a newly inserted row.
    pub async fn get_or_create<T: Model>(
        &mut self,
        key: impl IntoIterator<Item = Assignment<T>>,
        defaults: impl IntoIterator<Item = Assignment<T>>,
    ) -> Result<(T, bool)> {
        self.tx.get_or_create(key, defaults).await
    }
    pub async fn one<T: Model>(&mut self, query: &QuerySet<T>) -> Result<T> {
        self.tx.one(query).await
    }
    pub async fn lock_one<T: Model>(&mut self, query: &QuerySet<T>) -> Result<T> {
        self.tx.lock_one(query).await
    }
    pub async fn update_where<T: Model>(
        &mut self,
        query: &QuerySet<T>,
        changes: Vec<Assignment<T>>,
    ) -> Result<u64> {
        self.tx.update_where(query, changes).await
    }
    /// Arrange local, non-durable work after a successful commit. For
    /// durable notifications use Resource::notify_on_create or notify_on_update.
    pub fn after_commit(&mut self, f: impl FnOnce() + Send + 'static) -> Result<()> {
        self.tx.after_commit(f)
    }

    /// Run the bound insert or revision-checked update exactly once. Return
    /// the receipt to the framework so it can commit the whole operation.
    pub async fn save(mut self) -> Result<Saved<M>> {
        let target = match &self.update {
            Some((query, id, version)) => Some((query, M::Id::from_object_id(*id)?, *version)),
            None => None,
        };
        let row = apply(&mut self.tx, self.changes, target).await?;
        Ok(Saved {
            tx: self.tx,
            row,
            request: self.request,
        })
    }
}

async fn apply<M: Model>(
    tx: &mut Transaction,
    changes: Vec<Assignment<M>>,
    target: Option<(&QuerySet<M>, M::Id, Option<Revision>)>,
) -> Result<M> {
    match target {
        Some((query, id, version)) => {
            query
                .update_on(tx.connection_mut(), id, version, changes)
                .await
        }
        None => tx.insert_resource(changes).await,
    }
}

impl<M: Model> Writers<M> {
    pub(super) fn custom(&self, create: bool) -> bool {
        if create {
            self.create.is_some()
        } else {
            self.edit.is_some()
        }
    }
    pub(super) fn notifications(&self) -> bool {
        self.notify_create || self.notify_edit
    }
    pub(super) fn validate(&self, name: &str, read_only: bool) -> Result<()> {
        if self.duplicate {
            return Err(Error::Schema(format!(
                "{name}: duplicate create or update handler"
            )));
        }
        if read_only && (self.create.is_some() || self.edit.is_some() || self.notifications()) {
            return Err(Error::Schema(format!(
                "{name}: write handlers and notifications require a writable resource"
            )));
        }
        Ok(())
    }

    pub(super) async fn write(
        &self,
        mut tx: Transaction,
        actor: &Actor,
        bound: super::bind::Bound<M>,
        target: Option<(&QuerySet<M>, M::Id, Option<Revision>)>,
    ) -> Result<(Transaction, M)> {
        let handler = if target.is_none() {
            self.create.as_ref()
        } else {
            self.edit.as_ref()
        };
        let Some(handler) = handler else {
            let row = apply(&mut tx, bound.changes, target).await?;
            return Ok((tx, row));
        };
        let request = Arc::new(());
        let view = WriteView {
            tx,
            input: bound.input,
            previous: bound.previous,
            actor: actor.clone(),
            changes: bound.changes,
            update: target.map(|(q, id, version)| (q.clone(), id.object_id(), version)),
            request: request.clone(),
        };
        // The view owns the authorized transaction. Guard both constructing
        // and polling the callback, including writers called by staff actions.
        let saved = crate::data::current::borrowed(async { handler(view).await }).await?;
        // An app can keep a receipt from another invocation. It cannot
        // exchange transactions or attach another actor to the audit.
        if !Arc::ptr_eq(&saved.request, &request) {
            return Err(Error::Forbidden);
        }
        Ok((saved.tx, saved.row))
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Replace the generated create handler on HTML, API and admin routes.
    /// All three use the same authorization, binding and commit path.
    pub fn on_create<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(WriteView<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Saved<M>>> + Send + 'static,
    {
        self.writers.duplicate |= self
            .writers
            .create
            .replace(Box::new(move |view| Box::pin(f(view))))
            .is_some();
        self
    }
    /// Replace the edit handler, including edits from staff callbacks.
    /// Named transitions, deletes and uploads keep their own handlers.
    pub fn on_update<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(WriteView<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Saved<M>>> + Send + 'static,
    {
        self.writers.duplicate |= self
            .writers
            .edit
            .replace(Box::new(move |view| Box::pin(f(view))))
            .is_some();
        self
    }
    /// Enqueue one create event on successful commit. Requires a revision.
    pub fn notify_on_create(mut self) -> Self {
        self.writers.notify_create = true;
        self
    }
    /// Enqueue one edit event on successful commit. Requires a revision.
    pub fn notify_on_update(mut self) -> Self {
        self.writers.notify_edit = true;
        self
    }
}
