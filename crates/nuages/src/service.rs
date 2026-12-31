//! A service operation owns one connection and a freshly authenticated actor.
//! The application chooses the membership model and its business permissions.
use crate::{
    Application, Context, Deadline, Error, Result,
    app::Runtime,
    auth::{AccountKey, Actor},
    data::{
        AccountRef, Column, Entity, Filter, Key, Model, QuerySet, RecordKey, Transaction, UuidKey,
    },
    db::TxMode,
    effects::Event,
    operations::log::LocalCommand,
    web::Credential,
};
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

mod retry;
pub use retry::{Retry, retry_atomic};

/// A trusted command borrows neither HTTP request data nor SQLx types.
/// Returning an error before commit drops the transaction and rolls it back.
pub struct Command {
    #[cfg(feature = "cache")]
    pub(crate) reads: crate::cache::Reads,
    tx: Transaction,
    actor: Arc<Actor>,
    request_id: String,
    local: Option<LocalCommand>,
    state: Arc<Runtime>,
    #[cfg(feature = "images")]
    pub(crate) attachments: Vec<StagedImage>,
}

impl Deref for Command {
    type Target = Transaction;
    fn deref(&self) -> &Transaction {
        &self.tx
    }
}
impl DerefMut for Command {
    fn deref_mut(&mut self) -> &mut Transaction {
        &mut self.tx
    }
}

pub(crate) enum CommandSource<'a> {
    Request(&'a Credential),
    Local(AccountKey),
    Task(i64),
}

impl Runtime {
    pub(crate) async fn transaction(&self) -> Result<Transaction> {
        self.transaction_for(TxMode::Write, None).await
    }

    pub(crate) async fn transaction_for(
        &self,
        mode: TxMode,
        deadline: Option<&Deadline>,
    ) -> Result<Transaction> {
        let tx = Transaction::begin(&self.pool, self.storage.clone(), mode, deadline).await?;
        #[cfg(feature = "images")]
        let tx = {
            let mut tx = tx;
            if !tx.is_read_only() {
                tx.media = self.media.values().next().cloned();
            }
            tx
        };
        Ok(tx)
    }

    pub(crate) async fn command(
        self: &Arc<Self>,
        source: CommandSource<'_>,
        request_id: String,
        mode: TxMode,
        deadline: Option<&Deadline>,
    ) -> Result<Command> {
        // An explicit report needs the authenticated reader, never a write
        // command, audit ledger or task worker. Leave ordinary service
        // commands (including those from GET) and task execution opt-in.
        let report = mode == TxMode::Snapshot
            && matches!(&source, CommandSource::Request(_) | CommandSource::Local(_));
        if !self.commands && !report {
            return Err(Error::Schema(
                "enable App::commands for a service operation".into(),
            ));
        }
        let auth = self.auth.as_ref().ok_or(Error::LoginRequired)?;
        let mut tx = self.transaction_for(mode, deadline).await?;
        let conn = tx.connection_mut();
        // The credential lookup pins the same view used by subsequent
        // snapshot queries. Writes additionally lock the current authority.
        let actor = match source {
            CommandSource::Request(Credential::Token(access)) => {
                auth.token_actor_on(conn, access, mode == TxMode::Write)
                    .await?
            }
            CommandSource::Request(Credential::Session(session)) if mode == TxMode::Write => {
                auth.actor_on(conn, session).await?
            }
            CommandSource::Request(Credential::Session(session)) => {
                auth.reader_on(conn, session).await?
            }
            CommandSource::Local(key) => auth.operator_on(conn, key, mode == TxMode::Write).await?,
            CommandSource::Task(id) => auth.command_actor(conn, id, true).await?,
        };
        let actor = Arc::new(actor);
        tx.reader = Some(actor.clone());
        Ok(Command {
            #[cfg(feature = "cache")]
            reads: Default::default(),
            tx,
            actor,
            request_id,
            local: None,
            state: self.clone(),
            #[cfg(feature = "images")]
            attachments: vec![],
        })
    }
}

impl Application {
    /// Start a write transaction with a shared cancellation and time budget.
    /// The budget starts before pool acquisition and includes COMMIT.
    pub async fn transaction_with(&self, deadline: &Deadline) -> Result<Transaction> {
        self.state
            .transaction_for(TxMode::Write, Some(deadline))
            .await
    }

    /// Open one stable, read-only view of registered storage models for
    /// trusted local reports. Network handlers should use [Context::snapshot]
    /// to recheck session identity and permissions in the same view.
    pub async fn snapshot(&self) -> Result<Transaction> {
        self.local_snapshot(None).await
    }

    /// [Self::snapshot] with one budget for acquisition and all reads.
    pub async fn snapshot_with(&self, deadline: &Deadline) -> Result<Transaction> {
        self.local_snapshot(Some(deadline)).await
    }

    async fn local_snapshot(&self, deadline: Option<&Deadline>) -> Result<Transaction> {
        let mut tx = self
            .state
            .transaction_for(TxMode::Snapshot, deadline)
            .await?;
        tx.connection_mut().pin_snapshot().await?;
        Ok(tx)
    }

    /// Open a read-only report for a trusted local operator. An account
    /// configuration is sufficient, even without [crate::App::commands]. A typed
    /// `Key<M>` or `UuidKey<M>` selects an active account. Its grants and
    /// the data are read from the same snapshot. Authorize the report with
    /// [Command::actor] and use [Transaction::resource] for mounted models.
    /// For an HTTP request use [Context::snapshot] instead.
    pub async fn snapshot_for(&self, user: impl Into<AccountKey>) -> Result<Command> {
        self.start_local(user.into(), TxMode::Snapshot, None).await
    }

    /// [Self::snapshot_for] with one budget for acquisition, identity,
    /// queries and commit.
    pub async fn snapshot_for_with(
        &self,
        user: impl Into<AccountKey>,
        deadline: &Deadline,
    ) -> Result<Command> {
        self.start_local(user.into(), TxMode::Snapshot, Some(deadline))
            .await
    }

    /// Start a trusted local command for a real, active account. Network
    /// callers must use Context::command to bind the current credential.
    pub async fn command<M: Entity>(&self, user: Key<M>) -> Result<Command> {
        self.start_local(user.into(), TxMode::Write, None).await
    }

    /// Apply a deadline to a trusted local command, including actor validation.
    pub async fn command_with<M: Entity>(
        &self,
        user: Key<M>,
        deadline: &Deadline,
    ) -> Result<Command> {
        self.start_local(user.into(), TxMode::Write, Some(deadline))
            .await
    }

    /// Start a trusted local command using a UUID account's public key.
    /// Both the registered Rust marker and live mapping must still match
    /// when the current account is locked.
    pub async fn command_uuid<M: Entity>(&self, user: UuidKey<M>) -> Result<Command> {
        self.start_local(user.into(), TxMode::Write, None).await
    }

    async fn start_local(
        &self,
        user: AccountKey,
        mode: TxMode,
        deadline: Option<&Deadline>,
    ) -> Result<Command> {
        let mut local = LocalCommand::new();
        let mut command = self
            .state
            .command(CommandSource::Local(user), local.id.clone(), mode, deadline)
            .await
            .inspect_err(|error| local.failed(error))?;
        command.local = Some(local);
        Ok(command)
    }
}

impl Context {
    fn command_mode(&self) -> TxMode {
        if self.read_only {
            TxMode::Read
        } else {
            TxMode::Write
        }
    }

    /// Recheck the credential after acquiring the transaction, including any
    /// permission changes made while this request parsed its body.
    pub async fn command(&self) -> Result<Command> {
        self.request_command(self.command_mode(), None).await
    }

    /// Start a service command with a caller-selected storage deadline.
    /// The same credential checks and safe-method restrictions still apply.
    pub async fn command_with(&self, deadline: &Deadline) -> Result<Command> {
        self.request_command(self.command_mode(), Some(deadline))
            .await
    }

    /// Recheck the credential and read a report from one database snapshot.
    /// Use the returned command's actor for authorization. Grants and data
    /// reflect the same point in time until commit or rollback. This command
    /// is read-only even in a POST handler. Keep snapshots short and open
    /// a new command for later work.
    pub async fn snapshot(&self) -> Result<Command> {
        self.request_command(TxMode::Snapshot, None).await
    }

    /// [Self::snapshot] with a shared deadline including credential checks.
    pub async fn snapshot_with(&self, deadline: &Deadline) -> Result<Command> {
        self.request_command(TxMode::Snapshot, Some(deadline)).await
    }

    async fn request_command(&self, mode: TxMode, deadline: Option<&Deadline>) -> Result<Command> {
        self.require_user()?;
        let credential = self.credential.as_ref().ok_or(Error::LoginRequired)?;
        let cmd = self
            .state
            .command(
                CommandSource::Request(credential),
                self.id.clone(),
                mode,
                deadline,
            )
            .await?;
        #[cfg(feature = "cache")]
        let cmd = if mode == TxMode::Snapshot && self.read_only {
            let mut cmd = cmd;
            cmd.reads.select(self)?;
            cmd
        } else {
            cmd
        };
        Ok(cmd)
    }
}

impl Command {
    #[cfg(feature = "cache")]
    pub(crate) fn runtime_for_cache(&self) -> &Runtime {
        &self.state
    }

    pub fn actor(&self) -> &Actor {
        &self.actor
    }
    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    /// Select an organization through the current actor's active membership.
    /// The model must be scoped to the organization and uniquely identify
    /// this account in it. Check application-specific permissions on the
    /// returned row, such as permission to approve or place an order.
    ///
    /// Call once at the start of an operation. Writes lock the membership
    /// until the command finishes. Use [Context::snapshot] for a report whose
    /// permissions and reads must share one point in time. A failed membership
    /// check prevents further work and commit, including across savepoints.
    pub async fn membership<Root: Model, Member: Model, Account: Entity>(
        &mut self,
        organization: impl RecordKey<Root>,
        user: Column<Member, impl AccountRef<Account>>,
        active: Column<Member, bool>,
    ) -> Result<Member> {
        let member = self
            .tx
            .membership(&self.actor, organization, user, active)
            .await
            .inspect_err(|error| {
                // A failed membership is terminal even across savepoints.
                if let Some(local) = &mut self.local {
                    local.failed(error);
                }
            })?;
        #[cfg(feature = "cache")]
        if self.reads.request.is_some() {
            self.reads.membership(&member)?;
        }
        Ok(member)
    }

    /// Run part of this command under a savepoint with the same actor,
    /// request, access rules and organization. An error discards this
    /// part's audits, notices, callbacks and staged attachments together.
    /// See [Transaction::savepoint] for cancellation and rollback semantics.
    pub async fn savepoint<T>(
        &mut self,
        work: impl AsyncFnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        #[cfg(feature = "images")]
        let keep = self.attachments.len();
        let result = Transaction::savepoint_for(self, |cmd| Ok(&mut cmd.tx), work).await;
        #[cfg(feature = "images")]
        if result.is_err() {
            self.attachments.truncate(keep);
        }
        result
    }

    /// Save a successful action on an in-scope object. An event is only
    /// deliverable after commit. A failed record poisons the transaction.
    /// With [crate::App::audit_scopes], context comes from the transaction,
    /// never from client form fields or a caller-provided audit label.
    pub async fn record<M: Model>(
        &mut self,
        id: impl RecordKey<M>,
        action: &str,
        fields: &[&str],
        version: i64,
        notify: bool,
    ) -> Result<()> {
        self.tx.require_write()?;
        if action.trim().is_empty() || version < 1 {
            self.tx.rollback_only = true;
            return Err(Error::Invalid("audit action or revision"));
        }
        let scope = self.state.audit_scope(self.tx.organization());
        // The root itself has no scope column. A command for one root
        // cannot describe another root's row as belonging to this scope.
        if let crate::AuditScope::Organization { table, key } = &scope
            && table == M::TABLE
            && *key != id.object_id()
        {
            self.tx.rollback_only = true;
            return Err(Error::NotFound);
        }
        if let Err(e) = self.tx.get(&QuerySet::<M>::new(Filter::all()), id).await {
            self.tx.rollback_only = true;
            return Err(e);
        }
        self.tx.rollback_only = true;
        Event {
            request_id: &self.request_id,
            actor: self.actor.id,
            resource: M::NAME,
            id: id.object_id(),
            action,
            fields,
            revision: Some(version),
        }
        .record(self.tx.connection_mut(), true, notify, scope)
        .await?;
        self.tx.rollback_only = false;
        Ok(())
    }

    /// Enqueue a committed fact about an in-scope storage model. A revision
    /// column must match the locked row. Otherwise supply a positive event
    /// sequence owned by the application. Failure prevents a partial commit.
    pub async fn enqueue<M: Model>(
        &mut self,
        task: crate::tasks::TaskKey,
        id: impl RecordKey<M>,
        revision: i64,
    ) -> Result<String> {
        self.tx.require_write()?;
        let row = self
            .tx
            .lock(&QuerySet::<M>::new(Filter::all()), id)
            .await
            .inspect_err(|_| self.tx.rollback_only = true)?;
        self.tx.rollback_only = true;
        if revision < 1 || row.revision().is_some_and(|v| v.get() != revision) {
            return Err(Error::StaleVersion);
        }
        if let Some((table, root)) = self.tx.organization()
            && table == M::TABLE
            && root != id.object_id()
        {
            return Err(Error::NotFound);
        }
        let input = crate::tasks::TaskInput::Command {
            model: M::NAME.into(),
            object: id.object_id(),
            revision,
        };
        let receipt = self
            .state
            .tasks
            .enqueue::<M>(&mut self.tx, task, &self.actor, &self.request_id, input)
            .await?;
        self.tx.rollback_only = false;
        Ok(receipt)
    }

    pub async fn commit(self) -> Result<()> {
        let result = self.tx.commit().await;
        if let Some(local) = self.local {
            local.finish(&result);
        }
        #[cfg(feature = "images")]
        if result.is_ok() || matches!(result, Err(Error::CommitUnknown)) {
            for mut file in self.attachments {
                file.stage.take();
            }
        }
        result
    }
    pub async fn rollback(self) -> Result<()> {
        let result = self.tx.rollback().await;
        if let Some(local) = self.local {
            local.finish(&result);
        }
        result
    }
}

#[cfg(feature = "images")]
pub(crate) const SLOT: &str = "\0command";

#[cfg(feature = "images")]
pub use images::StagedImage;

#[cfg(feature = "images")]
mod images {
    use super::*;
    use crate::media::{Media, Staged};
    use std::{
        any::TypeId,
        io::{Seek, Write},
    };
    use tempfile::NamedTempFile;

    /// Staging happens before taking the application's write transaction.
    /// Only the owning runtime can link a staged object. An unclaimed file
    /// remains recoverable by the ordinary expiry sweep after a crash.
    pub struct StagedImage {
        state: Arc<Runtime>,
        pub(super) stage: Option<Staged>,
        digest: String,
    }
    impl StagedImage {
        pub fn digest(&self) -> &str {
            &self.digest
        }
    }
    impl Drop for StagedImage {
        fn drop(&mut self) {
            let Some(stage) = self.stage.take() else {
                return;
            };
            if let Some(media) = self.state.media.get(SLOT).cloned()
                && let Ok(runtime) = tokio::runtime::Handle::try_current()
            {
                runtime.spawn(async move {
                    // The conditional UPDATE checks for a committed link.
                    // A stopped process can resume cleanup from the ledger.
                    if media.abort(&stage).await.is_ok() {
                        let _ = media.cleanup().await;
                    }
                });
            }
        }
    }

    impl Runtime {
        pub(crate) fn command_media(&self) -> Result<&Media> {
            self.media
                .get(SLOT)
                .ok_or_else(|| Error::Schema("no command image storage selected".into()))
        }

        async fn stage_image(self: &Arc<Self>, mut file: NamedTempFile) -> Result<StagedImage> {
            let media = self.command_media()?;
            let (digest, file) = tokio::task::spawn_blocking(move || -> Result<_> {
                file.rewind()?;
                let hash = crate::media::file_digest(&mut file)?;
                file.rewind()?;
                Ok((hex::encode(hash), file))
            })
            .await
            .map_err(|_| Error::Internal)??;
            let stage = media.stage(file).await?;
            Ok(StagedImage {
                state: self.clone(),
                stage: Some(stage),
                digest,
            })
        }
    }
    impl Application {
        pub async fn stage_image(&self, bytes: &[u8]) -> Result<StagedImage> {
            if bytes.len() > self.state.command_media()?.max_upload_bytes() {
                return Err(Error::BodyLimit);
            }
            let data = bytes.to_vec();
            let file = tokio::task::spawn_blocking(move || -> Result<_> {
                let mut file = NamedTempFile::new()?;
                file.write_all(&data)?;
                Ok(file)
            })
            .await
            .map_err(|_| Error::Internal)??;
            self.state.stage_image(file).await
        }
    }
    impl Context {
        pub async fn stage_image(&mut self) -> Result<StagedImage> {
            self.require_user()?;
            let file = self
                .upload
                .take()
                .ok_or_else(|| Error::field("file", "required"))?;
            self.state.stage_image(file).await
        }
    }
    impl Command {
        pub async fn attach<M: Model>(
            &mut self,
            id: impl RecordKey<M>,
            image: StagedImage,
        ) -> Result<()> {
            self.tx.require_write()?;
            if !Arc::ptr_eq(&self.state, &image.state)
                || self.state.storage.command_image != Some(TypeId::of::<M>())
            {
                self.tx.rollback_only = true;
                return Err(Error::Forbidden);
            }
            if let Err(e) = self.tx.lock(&QuerySet::<M>::new(Filter::all()), id).await {
                self.tx.rollback_only = true;
                return Err(e);
            }
            self.tx.rollback_only = true;
            let stage = image.stage.as_ref().ok_or(Error::Storage)?;
            self.state
                .command_media()?
                .attach(self.tx.connection_mut(), M::TABLE, id.object_id(), stage)
                .await?;
            self.attachments.push(image);
            self.tx.rollback_only = false;
            Ok(())
        }

        /// Read the current attachment only after app-level authorization.
        /// Release the borrowed connection before object I/O, even on a
        /// single-connection pool.
        pub async fn image<M: Model>(
            mut self,
            id: impl RecordKey<M>,
            thumbnail: bool,
        ) -> Result<(Vec<u8>, &'static str)> {
            if self.state.storage.command_image != Some(TypeId::of::<M>()) {
                return Err(Error::Forbidden);
            }
            self.tx.get(&QuerySet::<M>::new(Filter::all()), id).await?;
            let media = self.state.command_media()?.clone();
            let file = media
                .current(self.tx.connection_mut(), M::TABLE, id.object_id())
                .await?
                .ok_or(Error::NotFound)?;
            let limit = self.tx.connection_mut().deadline()?.cloned();
            self.rollback().await?;
            let read = media.read(&file, if thumbnail { "thumb" } else { "display" });
            match limit {
                Some(deadline) => deadline.wait(read).await?,
                None => read.await,
            }
        }
    }
}
