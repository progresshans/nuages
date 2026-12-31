//! An action receives one checked selection. No HTTP operation is generated
//! on a public surface. The runtime owns the eventual commit and audit.
mod controls;
mod execute;

use super::{Admin, Assignment, Model, Policy, Resource};
use crate::{
    Error, Form, Response, Result, Values,
    auth::Actor,
    data::{Field, HasColumns, ObjectId, RecordKey, Revision, Row, Selection, Transaction},
    tasks::TaskKey,
};
use futures_util::future::BoxFuture;
use serde_json::Value;
use std::{collections::BTreeSet, marker::PhantomData, sync::Arc};

type Handler = dyn Fn(Work) -> BoxFuture<'static, Result<AdminResult>> + Send + Sync;

/// A staff-only operation. The stable slug identifies both its route and
/// its audit records. The default is a single atomic change on selected rows.
pub struct AdminAction<M> {
    pub(super) callback: Callback,
    model: PhantomData<fn() -> M>,
}

pub(super) struct Callback {
    pub(super) slug: &'static str,
    label: &'static str,
    confirm: Option<&'static str>,
    pub(super) form: Option<Form>,
    permit: fn(&Actor) -> bool,
    writable: bool,
    pub(super) list: bool,
    pub(super) detail: bool,
    across: bool,
    pub(super) task: Option<TaskKey>,
    handler: Box<Handler>,
}

impl<M: Model> AdminAction<M> {
    pub fn new<F, Fut>(slug: &'static str, handler: F) -> Self
    where
        F: Fn(AdminSelection<M>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<AdminResult>> + Send + 'static,
    {
        Self {
            model: PhantomData,
            callback: Callback {
                slug,
                label: slug,
                confirm: None,
                form: None,
                permit: |_| true,
                writable: true,
                list: true,
                detail: false,
                across: false,
                task: None,
                handler: Box::new(move |work| {
                    let ids = work
                        .keys
                        .iter()
                        .map(|(id, _)| M::Id::from_object_id(*id))
                        .collect::<Result<Vec<_>>>();
                    match ids {
                        Ok(ids) => Box::pin(handler(AdminSelection { work, ids })),
                        Err(error) => Box::pin(async { Err(error) }),
                    }
                }),
            },
        }
    }

    pub fn label(mut self, label: &'static str) -> Self {
        self.callback.label = label;
        self
    }

    /// Offer this action on saved records as well as the list.
    pub fn on_detail(mut self) -> Self {
        self.callback.detail = true;
        self
    }

    pub fn detail_only(mut self) -> Self {
        self.callback.list = false;
        self.on_detail()
    }

    /// Include an explicit "all matching rows" option. Always asks for
    /// confirmation and rechecks the matching keys and revisions on submit.
    pub fn allow_all(mut self) -> Self {
        self.callback.across = true;
        self
    }

    pub fn confirm(mut self, question: &'static str) -> Self {
        self.callback.confirm = Some(question);
        self
    }

    /// Prompt for extra values before calling the handler.
    pub fn form(mut self, form: Form) -> Self {
        self.callback.form = Some(form);
        self
    }

    /// Additional permission, checked at presentation and again at execution.
    /// This cannot override model access, membership or a read-only surface.
    pub fn permit(mut self, permit: fn(&Actor) -> bool) -> Self {
        self.callback.permit = permit;
        self
    }

    /// A download or report uses a read snapshot and the normal view grant.
    pub fn read_only(mut self) -> Self {
        self.callback.writable = false;
        self
    }

    /// Queue a job per affected row at its committed version. The worker
    /// must recheck the current account and resource before delivery.
    pub fn enqueue(mut self, task: TaskKey) -> Self {
        self.callback.task = Some(task);
        self
    }
}

impl<M: Model> Admin<M> {
    /// Add a staff-only function alongside any named resource transitions.
    pub fn action_with(mut self, action: AdminAction<M>) -> Self {
        self.callbacks.push(action.callback);
        self
    }
}

struct Work {
    tx: Transaction,
    actor: Actor,
    input: Values,
    keys: Vec<(ObjectId, Option<Revision>)>,
    rows: Vec<Row>,
    readable: BTreeSet<&'static str>,
    writable: bool,
    token: Arc<()>,
}

/// The authenticated, currently visible rows for one invocation, sorted
/// by primary key. Reads use the already selected rows. No database lease
/// or unprojected model is exposed to the handler.
pub struct AdminSelection<M: Model> {
    work: Work,
    ids: Vec<M::Id>,
}

/// A response and optional changes bound to the originating request.
/// Returning an error instead rolls back all staged work.
#[must_use]
pub struct AdminResult {
    work: Work,
    changes: Vec<(&'static Field, Value)>,
    message: Option<String>,
    response: Option<Response>,
}

impl AdminResult {
    /// Show a message on the authorized staff list after commit.
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Return a download, local redirect, or another response after commit.
    pub fn response(mut self, response: Response) -> Self {
        self.response = Some(response);
        self
    }
}

impl<M: Model> AdminSelection<M> {
    pub fn actor(&self) -> &Actor {
        &self.work.actor
    }
    pub fn input(&self) -> &Values {
        &self.work.input
    }
    pub fn ids(&self) -> &[M::Id] {
        &self.ids
    }

    /// Read selected local columns from the locked rows or read snapshot.
    /// Every row must permit each selected column. A hidden value is never
    /// substituted with a NULL, an empty string or a raw relationship key.
    pub fn values<S: Selection<M>>(
        &self,
        select: impl FnOnce(&M::Columns) -> S,
    ) -> Result<Vec<S::Output>>
    where
        M: HasColumns,
    {
        let mut fields = Vec::new();
        select(M::cols()).fields(&mut fields)?;
        let names = fields
            .into_iter()
            .map(|field| {
                if !self.work.readable.contains(field.name) {
                    return Err(Error::Forbidden);
                }
                Ok(field.column.to_owned())
            })
            .collect::<Result<Vec<_>>>()?;
        self.work
            .rows
            .iter()
            .map(|row| S::decode(row, &mut names.iter()))
            .collect()
    }

    /// Insert an accompanying storage-only record on the same connection.
    /// The selected model must go through the administrator's update path.
    pub async fn insert<T: Model>(&mut self, changes: impl Into<Vec<Assignment<T>>>) -> Result<T> {
        if !self.work.writable || T::TABLE == M::TABLE {
            return Err(Error::Forbidden);
        }
        let tx = &mut self.work.tx;
        tx.insert(changes.into())
            .await
            .inspect_err(|_| tx.rollback_only = true)
    }

    /// Register disposable work. Use [AdminAction::enqueue] for durable work.
    pub fn after_commit(&mut self, run: impl FnOnce() + Send + 'static) -> Result<()> {
        if !self.work.writable {
            return Err(Error::Forbidden);
        }
        self.work.tx.after_commit(run)
    }

    /// Return literal assignments to apply through the normal edit binder
    /// and custom writer on every selected row. No extra await is needed.
    pub fn update<A: Into<Vec<Assignment<M>>>>(
        self,
        values: impl FnOnce(&M::Columns) -> A,
    ) -> Result<AdminResult>
    where
        M: HasColumns,
    {
        if !self.work.writable {
            return Err(Error::Forbidden);
        }
        let changes = values(M::cols())
            .into()
            .into_iter()
            .map(Assignment::edit_value)
            .collect::<Result<Vec<_>>>()?;
        if changes.is_empty() {
            return Err(Error::field("", "empty_change"));
        }
        let mut outcome = self.complete();
        outcome.changes = changes;
        Ok(outcome)
    }

    pub fn complete(self) -> AdminResult {
        AdminResult {
            work: self.work,
            changes: Vec::new(),
            message: None,
            response: None,
        }
    }

    pub fn success(self, message: impl Into<String>) -> AdminResult {
        self.complete().message(message)
    }

    pub fn respond(self, response: Response) -> AdminResult {
        self.complete().response(response)
    }
}

impl<M: Policy<Site>, Site: 'static> Resource<M, Site> {
    pub(super) fn callbacks(&self) -> &[Callback] {
        self.admin.as_ref().map_or(&[], |a| &a.callbacks)
    }

    pub(super) fn writes_from_actions(&self) -> bool {
        self.callbacks().iter().any(|a| a.writable)
    }

    pub(super) fn validate_callbacks(&self) -> Result<()> {
        let mut slugs = BTreeSet::new();
        for cb in self.callbacks() {
            let invalid = |msg: &str| Error::Schema(format!("{}.{}: {msg}", self.name, cb.slug));
            let blank = |text: &str| text.trim().is_empty() || text.chars().any(char::is_control);
            if cb.slug.is_empty()
                || !cb
                    .slug
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || !slugs.insert(cb.slug)
                || matches!(cb.slug, "create" | "edit" | "delete")
                || self
                    .transitions
                    .iter()
                    .any(|op| op.action.name() == cb.slug || op.slug == cb.slug)
                || blank(cb.label)
                || cb.confirm.is_some_and(blank)
            {
                return Err(invalid("choose a unique action slug and visible label"));
            }
            if cb.writable && !self.admin_writable() {
                return Err(invalid("a read-only editor cannot install a write action"));
            }
            if cb.across && !cb.list {
                return Err(invalid("all matching rows requires a list action"));
            }
            if cb.task.is_some() && (!cb.writable || Self::revision().is_none()) {
                return Err(invalid("queued actions need writable versioned records"));
            }
            if let Some(form) = &cb.form {
                form.validate(&[])?;
                if ["selected", "version", "across", "confirmed", "csrf"]
                    .into_iter()
                    .any(|key| form.accepts(key))
                    || form.repeated_names().next().is_some()
                {
                    return Err(invalid("choose distinct scalar action inputs"));
                }
            }
        }
        Ok(())
    }
}
