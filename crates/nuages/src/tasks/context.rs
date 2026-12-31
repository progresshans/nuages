use super::{Request, TaskInput, TaskKey, TaskRecord};
use crate::{
    Action, Command, Error, ObjectId, Result,
    app::Runtime,
    auth::Actor,
    data::{AccountRef, Column, Entity, Model, RecordKey, Transaction},
    db::TxMode,
    service::CommandSource,
};
use futures_util::future::BoxFuture;
use std::{any::Any, sync::Arc};

pub(crate) trait ResourceReader: Send + Sync {
    fn bindings(&self) -> &[(Action, TaskKey)];
    fn table(&self) -> &'static str;
    fn read<'a>(
        &'a self,
        tx: &'a mut Transaction,
        actor: &'a mut Actor,
        ctx: &'a TaskContext,
    ) -> BoxFuture<'a, Result<Box<dyn Any + Send>>>;
}

/// One attempt. The identifiers describe the committed event and are never
/// evidence of a current permission. External work should recheck authority
/// immediately before dispatch and pass [Self::id] to the provider.
pub struct TaskContext {
    runtime: Arc<Runtime>,
    id: String,
    key: TaskKey,
    input: TaskInput,
    attempt: u32,
    request: Option<Request>,
}

impl TaskContext {
    pub(super) fn new(
        runtime: Arc<Runtime>,
        key: TaskKey,
        record: &TaskRecord,
        request: Option<Request>,
    ) -> Self {
        Self {
            runtime,
            id: record.id.clone(),
            key,
            input: record.input.clone(),
            attempt: record.attempts,
            request,
        }
    }

    pub(super) fn frame(&self) -> crate::data::current::Frame {
        use crate::data::current::Frame;
        match (&self.input, &self.request) {
            (TaskInput::Job { .. } | TaskInput::Schedule { .. }, _) => {
                Frame::Local(self.runtime.clone())
            }
            (TaskInput::Command { .. }, Some(request)) if self.organization().is_none() => {
                Frame::Task(
                    self.runtime.clone(),
                    request.actor,
                    request.request_id.as_str().into(),
                )
            }
            // Resource work and organization-scoped commands must re-establish
            // their policy or membership with the explicit task API.
            _ => Frame::Restricted,
        }
    }

    pub(crate) fn runtime(&self) -> &Arc<Runtime> {
        &self.runtime
    }

    /// A stable, opaque ID across attempts, claims and manual replay.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn key(&self) -> TaskKey {
        self.key
    }

    pub fn input(&self) -> &TaskInput {
        &self.input
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    pub fn origin(&self) -> &str {
        &self.runtime().origin
    }

    pub fn request_id(&self) -> Option<&str> {
        self.request.as_ref().map(|r| r.request_id.as_str())
    }

    /// Selector from the originating transaction. Use [Self::member_command]
    /// to verify current membership before acting on a scoped command.
    pub fn organization(&self) -> Option<(&str, ObjectId)> {
        let (table, key) = self.request.as_ref()?.organization.as_ref()?;
        Some((table, *key))
    }

    /// Open an unscoped service command under the original, currently
    /// active principal. Check business permissions and current row state.
    /// Finish the command before external I/O.
    pub async fn command(&self) -> Result<Command> {
        if self.organization().is_some() {
            return Err(Error::Forbidden);
        }
        self.open_command().await
    }

    /// Recheck and lock active membership in the exact original organization.
    /// The handler checks application-specific permissions on the returned
    /// row before acting. Scoped inputs cannot use [Self::command].
    pub async fn member_command<Root: Model, Member: Model, Account: Entity>(
        &self,
        user: Column<Member, impl AccountRef<Account>>,
        active: Column<Member, bool>,
    ) -> Result<(Command, Member)> {
        let (table, key) = self.organization().ok_or(Error::Forbidden)?;
        if table != Root::TABLE {
            return Err(Error::Forbidden);
        }
        let mut command = self.open_command().await?;
        let member = command
            .membership::<Root, Member, Account>(Root::Id::from_object_id(key)?, user, active)
            .await?;
        Ok((command, member))
    }

    async fn open_command(&self) -> Result<Command> {
        let TaskInput::Command { .. } = &self.input else {
            return Err(Error::Forbidden);
        };
        let request = self.request.as_ref().ok_or(Error::Forbidden)?;
        self.runtime
            .command(
                CommandSource::Task(request.actor),
                request.request_id.clone(),
                TxMode::Write,
                None,
            )
            .await
    }

    /// Maintenance jobs can use the application's storage-only models.
    /// Scheduled and standalone jobs have no user authority.
    pub async fn transaction(&self) -> Result<Transaction> {
        if !matches!(
            self.input,
            TaskInput::Schedule { .. } | TaskInput::Job { .. }
        ) {
            return Err(Error::Forbidden);
        }
        self.runtime.transaction().await
    }

    async fn current(&self) -> Result<(Actor, Box<dyn Any + Send>, Option<String>)> {
        let TaskInput::Resource { resource, .. } = &self.input else {
            return Err(Error::Forbidden);
        };
        let request = self.request.as_ref().ok_or(Error::Forbidden)?;
        let reader = self
            .runtime
            .tasks
            .resources
            .get(resource.as_str())
            .ok_or(Error::Forbidden)?;
        if reader.table() != request.table {
            return Err(Error::Forbidden);
        }
        let auth = self.runtime.auth.as_ref().ok_or(Error::LoginRequired)?;
        let mut tx = self.runtime.transaction_for(TxMode::Snapshot, None).await?;
        let email = auth
            .active_recipient_on(tx.connection_mut(), request.actor)
            .await?;
        let mut actor = auth.actor_by_id(tx.connection_mut(), request.actor).await?;
        let row = reader.read(&mut tx, &mut actor, self).await?;
        tx.rollback().await?;
        Ok((actor, row, email))
    }

    /// Read a permitted slot of the triggering resource at the exact revision.
    /// Recheck the task registration, active account and file read policy.
    /// No database connection is held across the object store transfer.
    #[cfg(feature = "files")]
    pub async fn attachments(&self, slot: &str) -> Result<Vec<crate::AttachedFile>> {
        self.checked_attachments(slot, None).await
    }

    /// Fetch the triggering revision's documents from a declared model field.
    /// A field of another model is rejected even if its slot name is identical.
    #[cfg(feature = "files")]
    pub async fn files<M: Model>(
        &self,
        field: crate::FileField<M>,
    ) -> Result<Vec<crate::AttachedFile>> {
        self.checked_attachments(field.name(), Some(std::any::TypeId::of::<M>()))
            .await
    }

    #[cfg(feature = "files")]
    async fn checked_attachments(
        &self,
        slot: &str,
        model: Option<std::any::TypeId>,
    ) -> Result<Vec<crate::AttachedFile>> {
        let TaskInput::Resource {
            resource,
            object,
            revision,
            ..
        } = self.input()
        else {
            return Err(Error::Forbidden);
        };
        let (actor, row, _) = self.current().await?;
        if model.is_some_and(|expected| row.as_ref().type_id() != expected) {
            return Err(Error::Forbidden);
        }
        drop(row);
        let organization = self.organization().map(|(_, id)| id.to_string());
        self.runtime()
            .attachments_for(
                actor.id,
                crate::AttachmentRef {
                    resource,
                    owner: &object.to_string(),
                    version: *revision,
                    slot,
                    organization: organization.as_deref(),
                },
            )
            .await
    }

    /// Load the committed revision under current account, organization and
    /// resource visibility rules. The typed model is for trusted application
    /// code only. Choose the fields the recipient is allowed to receive.
    pub async fn resource<M: Model>(&self) -> Result<(Actor, M)> {
        let (actor, row, _) = self.verified_resource().await?;
        Ok((actor, row))
    }

    /// Read the current active actor's verified address in the same snapshot
    /// as the authorized resource. Release the connection before returning.
    pub async fn verified_resource<M: Model>(&self) -> Result<(Actor, M, Option<String>)> {
        let (actor, row, email) = self.current().await?;
        let row = row.downcast::<M>().map_err(|_| Error::Forbidden)?;
        Ok((actor, *row, email))
    }

    /// Recheck the resource and its actor, never an arbitrary account id.
    pub async fn verified_email(&self) -> Result<Option<String>> {
        Ok(self.current().await?.2)
    }
}
