use std::{any::TypeId, borrow::Cow, sync::Arc};

use super::{
    AccountRef, Assignment, Column, Entity, Kind, Model, ModelRows, Page, QuerySet, RecordKey,
    Revision, Store,
    query::{self, Scope},
};
use crate::{
    db::{Conn, Dialect, Pool, QueryPlan, Statement, Tx, TxMode},
    error::{Error, Result},
};

mod batch;
mod savepoint;
mod through;
mod unique;
pub use through::{RelationChanges, Through};
pub use unique::OnConflict;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MembershipState {
    Unchecked,
    Verified,
    Denied,
}

/// Diagnostic SQL for one direct read. It contains schema identifiers and
/// placeholders, without bound values. Keep it in trusted developer tooling.
/// The database has not executed the query or produced an execution plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlPreview {
    pub sql: String,
    pub bind_count: usize,
}

/// Application-owned storage transaction. Only models registered for direct
/// storage are accessible, including inside relationship predicates. Mounted
/// resources and audited models keep their write guards. For projected reads
/// use [Self::resource] with a registered name.
///
/// Call `commit` after all steps succeed. Returning early with `?` drops the
/// transaction and rolls it back. Use `rollback` to wait for explicit rollback.
pub struct Transaction {
    inner: Tx,
    pub(crate) storage: Arc<crate::app::ModelAccess>,
    pub(crate) reader: Option<Arc<crate::auth::Actor>>,
    scope: Option<Scope>,
    membership: MembershipState,
    read_only: bool,
    // Explicit writes in an application scope can bypass the model terminals.
    // Invalidate result-local peers at commit, even after an uncertain reply.
    write_attempted: bool,
    // Allocation identity distinguishes frames at the same nesting depth.
    active_savepoint: Option<Arc<u32>>,
    callbacks: Vec<Box<dyn FnOnce() + Send>>,
    #[cfg(feature = "cache")]
    pub(crate) cache_changes: Vec<crate::cache::Invalidation>,
    #[cfg(feature = "images")]
    pub(crate) media: Option<crate::media::Media>,
    pub(crate) rollback_only: bool,
}

impl Transaction {
    pub(crate) async fn begin(
        pool: &Pool,
        storage: Arc<crate::app::ModelAccess>,
        mode: TxMode,
        deadline: Option<&crate::Deadline>,
    ) -> Result<Self> {
        let inner = pool.begin_with(mode, deadline).await?;
        Ok(Self::from_inner(inner, storage, mode))
    }

    /// An account signup already owns its write transaction. Keep ownership
    /// of that exact connection when staging a mounted profile and effects.
    pub(crate) fn from_signup(inner: Tx, storage: Arc<crate::app::ModelAccess>) -> Self {
        Self::from_inner(inner, storage, TxMode::Write)
    }

    fn from_inner(inner: Tx, storage: Arc<crate::app::ModelAccess>, mode: TxMode) -> Self {
        Self {
            inner,
            storage,
            reader: None,
            scope: None,
            membership: MembershipState::Unchecked,
            read_only: mode != TxMode::Write,
            write_attempted: false,
            active_savepoint: None,
            callbacks: Vec::new(),
            #[cfg(feature = "cache")]
            cache_changes: Vec::new(),
            #[cfg(feature = "images")]
            media: None,
            rollback_only: false,
        }
    }

    /// A read-only service operation permits queries and scope selection.
    /// Writes and explicit row locks return [`Error::Forbidden`].
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn require_write(&mut self) -> Result<()> {
        self.check_ready()?;
        if self.read_only {
            return Err(Error::Forbidden);
        }
        self.write_attempted = true;
        Ok(())
    }

    pub(crate) fn connection_mut(&mut self) -> &mut Conn {
        &mut self.inner
    }

    fn requires_rollback(&self) -> bool {
        self.rollback_only || self.membership == MembershipState::Denied || self.inner.aborted()
    }

    // A stopped lease may also have an unfinished batch or savepoint.
    // Preserve its reason before considering ordinary rollback-only state.
    pub(crate) fn check_ready(&mut self) -> Result<()> {
        self.inner.check_deadline()?;
        if self.requires_rollback() {
            return Err(Error::Storage);
        }
        Ok(())
    }

    fn authorize<M: Model>(&mut self) -> Result<()> {
        self.check_ready()?;
        if M::AUDIT_REQUIRED || !self.storage.direct.contains(&TypeId::of::<M>()) {
            return Err(Error::Forbidden);
        }
        Ok(())
    }

    fn scope_for<M: Model>(&mut self, key: impl RecordKey<M>) -> Result<Scope> {
        self.authorize::<M>()?;
        let selected = Scope::new::<M>(key);
        if M::SCOPE.is_some() || self.scope.is_some_and(|active| active != selected) {
            return Err(Error::Forbidden);
        }
        Ok(selected)
    }

    /// Select one trusted storage scope. This is intended for local operations
    /// such as provisioning. For actor-bound work use [crate::Command::membership].
    pub fn scope<M: Model>(&mut self, key: impl RecordKey<M>) -> Result<()> {
        self.scope = Some(self.scope_for::<M>(key)?);
        Ok(())
    }

    fn deny_membership(&mut self) {
        self.membership = MembershipState::Denied;
        self.scope = None;
    }

    /// Check the same declaration at resource assembly and for ad-hoc commands.
    pub(crate) fn validate_membership<Root: Model, Member: Model, Account: Entity>(
        user: Column<Member, impl AccountRef<Account>>,
        active: Column<Member, bool>,
    ) -> Result<()> {
        if Root::AUDIT_REQUIRED || Member::AUDIT_REQUIRED {
            return Err(Error::Invalid("membership requires storage-only models"));
        }
        let scope = Member::SCOPE.ok_or(Error::Invalid("membership scope"))?;
        let root = Member::field(scope)?;
        if Root::SCOPE.is_some()
            || root.target != Some(Root::TABLE)
            || root.nullable
            || !matches!(
                (root.kind, Root::KEY_KIND),
                (Kind::Ref, Kind::Key) | (Kind::UuidRef, Kind::UuidKey)
            )
        {
            return Err(Error::Invalid("membership scope"));
        }
        let identity = query::registered::<Member>(user.field())?;
        let enabled = query::registered::<Member>(active.field())?;
        if !matches!(
            (identity.kind, Account::KEY_KIND),
            (Kind::Ref, Kind::Key) | (Kind::UuidRef, Kind::UuidKey)
        ) || identity.nullable
            || identity.target != Some(Account::TABLE)
            || identity.target_columns != Account::COLUMNS
            || identity.name == scope
            || enabled.kind != Kind::Bool
            || enabled.nullable
        {
            return Err(Error::Invalid("membership columns"));
        }
        if !identity.unique
            && !Member::UNIQUE
                .iter()
                .any(|key| key.len() == 2 && key.contains(&scope) && key.contains(&identity.name))
        {
            return Err(Error::Invalid(
                "membership requires a unique organization and user pair",
            ));
        }
        Ok(())
    }

    pub(crate) async fn membership<
        Root: Model,
        Member: Model,
        Account: Entity,
        A: AccountRef<Account>,
    >(
        &mut self,
        actor: &crate::auth::Actor,
        organization: impl RecordKey<Root>,
        user: Column<Member, A>,
        active: Column<Member, bool>,
    ) -> Result<Member> {
        let candidate = self.scope_for::<Root>(organization).and_then(|scope| {
            self.authorize::<Member>()?;
            Ok(scope)
        });
        // Cancellation, an invalid declaration or a failed lookup must not
        // leave a route able to keep working under its previous scope.
        self.deny_membership();
        let candidate = candidate?;
        let account = A::for_actor(actor).ok_or(Error::Forbidden)?;
        Self::validate_membership::<Root, Member, Account>(user, active)?;
        let query = QuerySet::new(user.eq(account))
            .filter_expr(active.eq(true))
            .in_scope(Some(candidate))?;
        let member = query.single(&mut self.inner, !self.read_only).await?;
        self.scope = Some(candidate);
        self.membership = MembershipState::Verified;
        Ok(member)
    }

    /// The transaction's selected organization, independent of model-specific
    /// scope field names. Selection alone does not establish membership.
    pub fn organization(&self) -> Option<(&'static str, super::ObjectId)> {
        self.scope.map(|scope| (scope.table, scope.key))
    }

    pub(super) fn prepare<'q, M: Model>(
        &mut self,
        query: &'q QuerySet<M>,
    ) -> Result<Cow<'q, QuerySet<M>>> {
        self.authorize::<M>()?;
        query.check_dependencies(&self.storage.direct)?;
        if self.scope.is_none() && M::SCOPE.is_none() {
            return Ok(Cow::Borrowed(query));
        }
        Ok(Cow::Owned(
            query.clone().for_organization(self.organization())?,
        ))
    }

    pub async fn insert<M: Model>(&mut self, values: Vec<Assignment<M>>) -> Result<M> {
        self.require_write()?;
        self.authorize::<M>()?;
        // A successful INSERT can be followed by a failed read-back. Keep
        // the dependency even when the caller catches that error and commits.
        #[cfg(feature = "cache")]
        self.cache_changed::<M>();
        query::insert_scoped(&mut self.inner, values, self.scope).await
    }

    /// The resource owns authorization and the audit. Even trusted hooks
    /// cannot supply the scope column or substitute a raw storage selection.
    pub(crate) async fn insert_resource<M: Model>(
        &mut self,
        values: Vec<Assignment<M>>,
    ) -> Result<M> {
        self.require_write()?;
        if let Some(scope) = M::SCOPE
            && (self.membership != MembershipState::Verified
                || values.iter().any(|v| v.field().name == scope))
        {
            return Err(Error::Forbidden);
        }
        query::insert_scoped(&mut self.inner, values, self.scope).await
    }

    pub async fn get<M: Model>(&mut self, query: &QuerySet<M>, id: impl RecordKey<M>) -> Result<M> {
        self.prepare(query)?
            .get_on(&mut self.inner, id.into())
            .await
    }

    /// Fetch one position per requested key on this transaction. Missing and
    /// filtered rows yield `None`. Use a snapshot for a stable view across batches.
    pub async fn get_many<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        ids: &[M::Id],
    ) -> Result<Vec<Option<M>>> {
        self.prepare(query)?
            .get_many_on(&mut self.inner, ids, M::FIELDS.iter(), M::decode)
            .await
    }

    /// Read a matching row while retaining the write lock until this
    /// transaction ends. SQLite already reserved the writer at begin.
    pub async fn lock<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        id: impl RecordKey<M>,
    ) -> Result<M> {
        self.require_write()?;
        self.prepare(query)?
            .get_for_update(&mut self.inner, id.into())
            .await
    }

    /// Lock each selected row by ascending key on this connection. Missing
    /// and out-of-scope keys produce the same error.
    pub async fn lock_many<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        ids: &[M::Id],
    ) -> Result<Vec<M>> {
        self.require_write()?;
        self.prepare(query)?.lock_many(&mut self.inner, ids).await
    }

    /// Lock up to `limit` rows in query order, without locking a lookahead
    /// row for pagination. The DB may lock additional records while scanning.
    /// Nonblocking modes apply to row locks, not to connection or table waits.
    /// Use [Self::savepoint] to recover from a lock error within the same unit.
    pub async fn lock_rows<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        limit: u32,
        mode: crate::LockMode,
    ) -> Result<Vec<M>> {
        self.require_write()?;
        let query = self.prepare(query)?;
        let dialect = self.inner.dialect();
        let clause = dialect.lock_clause(mode)?;
        let mut sql = query.rows(dialect, &[], None, Some((i64::from(limit), 0)))?;
        sql.push(clause);
        sql.fetch_all(&mut self.inner)
            .await?
            .into_iter()
            .map(|row| M::decode(&super::Row(row)))
            .collect()
    }

    /// Write a single column on unversioned rows. A partial match or any
    /// failed chunk poisons the transaction, including when the future is dropped.
    pub async fn set_many<M: Model, T: Store>(
        &mut self,
        query: &QuerySet<M>,
        column: Column<M, T>,
        changes: Vec<(M::Id, T)>,
    ) -> Result<usize> {
        self.require_write()?;
        let query = self.prepare(query)?;
        self.rollback_only = true;
        let n = query.set_many_on(&mut self.inner, column, changes).await?;
        self.rollback_only = false;
        #[cfg(feature = "cache")]
        if n > 0 {
            self.cache_changed::<M>();
        }
        Ok(n)
    }

    /// Insert rows in input order without guessing generated keys. Read the
    /// results with an application key where a receipt needs those values.
    pub async fn insert_many<M: Model>(&mut self, rows: Vec<Vec<Assignment<M>>>) -> Result<usize> {
        self.require_write()?;
        self.authorize::<M>()?;
        self.insert_group(rows, None, query::clock::WriteTime::creation::<M>()?)
            .await
    }

    // The public entry point owns authorization and one clock sample.
    // Multiple MySQL insert savepoints belong to that same logical batch.
    async fn insert_group<M: Model>(
        &mut self,
        rows: Vec<Vec<Assignment<M>>>,
        target: Option<&query::Unique<M>>,
        clock: query::clock::WriteTime,
    ) -> Result<usize> {
        self.rollback_only = true;
        let n = query::insert_with_target(&mut self.inner, rows, self.scope, target, clock).await?;
        self.rollback_only = false;
        #[cfg(feature = "cache")]
        if n > 0 {
            self.cache_changed::<M>();
        }
        Ok(n)
    }

    /// Lock the single matching row, rejecting an empty or ambiguous result.
    pub async fn lock_one<M: Model>(&mut self, query: &QuerySet<M>) -> Result<M> {
        self.require_write()?;
        self.prepare(query)?.single(&mut self.inner, true).await
    }

    pub async fn one<M: Model>(&mut self, query: &QuerySet<M>) -> Result<M> {
        self.prepare(query)?.one_on(&mut self.inner).await
    }

    pub async fn first<M: Model>(&mut self, query: &QuerySet<M>) -> Result<Option<M>> {
        self.prepare(query)?.first_on(&mut self.inner).await
    }

    fn all_statement<M: Model>(&mut self, query: &impl ModelRows<M>) -> Result<Statement> {
        let plan = query.row_plan();
        self.prepare(plan.query)?
            .all_sql(self.inner.dialect(), plan.bounds)
    }

    fn page_statement<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        number: u32,
        size: u32,
    ) -> Result<Statement> {
        self.prepare(query)?
            .page_sql(self.inner.dialect(), number, size, &[])
    }

    fn count_statement<M: Model>(&mut self, query: &QuerySet<M>) -> Result<Statement> {
        self.prepare(query)?.count_sql(self.inner.dialect())
    }

    fn preview(&self, statement: Statement) -> Result<SqlPreview> {
        Ok(SqlPreview {
            bind_count: statement.bind_count(),
            sql: statement.preview_sql(self.inner.dialect())?,
        })
    }

    /// Compile [Self::all] with this transaction's access and scope checks.
    /// This does not execute a statement or retain any parameters.
    pub fn preview_all<M: Model>(&mut self, query: &impl ModelRows<M>) -> Result<SqlPreview> {
        let statement = self.all_statement(query)?;
        self.preview(statement)
    }

    /// Compile [Self::page] including the lookahead limit and offset bindings.
    pub fn preview_page<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        number: u32,
        size: u32,
    ) -> Result<SqlPreview> {
        let statement = self.page_statement(query, number, size)?;
        self.preview(statement)
    }

    /// Compile [Self::count] without the list's ordering or pagination.
    pub fn preview_count<M: Model>(&mut self, query: &QuerySet<M>) -> Result<SqlPreview> {
        let statement = self.count_statement(query)?;
        self.preview(statement)
    }

    /// Ask the database for the [Self::all] or [Self::stream] plan.
    /// Unlike [Self::preview_all], this sends one bound EXPLAIN through
    /// the current transaction. It never requests ANALYZE.
    pub async fn explain_all<M: Model>(&mut self, query: &impl ModelRows<M>) -> Result<QueryPlan> {
        self.all_statement(query)?.explain(&mut self.inner).await
    }

    /// Explain the scoped [Self::page] query, including the lookahead row.
    pub async fn explain_page<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        number: u32,
        size: u32,
    ) -> Result<QueryPlan> {
        self.page_statement(query, number, size)?
            .explain(&mut self.inner)
            .await
    }

    /// Explain [Self::count] with its own projection and no list ordering.
    pub async fn explain_count<M: Model>(&mut self, query: &QuerySet<M>) -> Result<QueryPlan> {
        self.count_statement(query)?.explain(&mut self.inner).await
    }

    /// Load all matching rows or the exact range chosen by [QuerySet::limit]
    /// and [QuerySet::offset]. Only [Self::page] asks for a lookahead row.
    pub async fn all<M: Model>(&mut self, query: &impl ModelRows<M>) -> Result<Vec<M>> {
        let plan = query.row_plan();
        self.prepare(plan.query)?
            .read_all(&mut self.inner, plan.bounds)
            .await
    }

    /// Decode one row at a time in query order, waiting for each visitor.
    /// The same scope and relationship permissions as [Self::all] apply.
    /// A transaction deadline includes time spent in the visitor.
    ///
    /// A visitor error or an interrupted stream discards the connection and
    /// prevents commit. Already performed external actions cannot be undone.
    pub async fn stream<M: Model, F: Future<Output = Result<()>>>(
        &mut self,
        query: &impl ModelRows<M>,
        visit: impl FnMut(M) -> F,
    ) -> Result<u64> {
        self.all_statement(query)?
            .stream(&mut self.inner, |row| M::decode(&super::Row(row)), visit)
            .await
    }

    pub async fn page<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        number: u32,
        size: u32,
    ) -> Result<Page<M>> {
        self.prepare(query)?
            .page_on(&mut self.inner, number, size)
            .await
    }

    pub async fn keys<M: Model>(&mut self, query: &QuerySet<M>) -> Result<Vec<M::Id>> {
        self.prepare(query)?.keys_on(&mut self.inner).await
    }

    pub async fn count<M: Model>(&mut self, query: &QuerySet<M>) -> Result<i64> {
        self.prepare(query)?.count_on(&mut self.inner).await
    }

    pub async fn exists<M: Model>(&mut self, query: &QuerySet<M>) -> Result<bool> {
        self.prepare(query)?.exists_on(&mut self.inner).await
    }

    /// Apply one scoped SQL UPDATE and return the matching row count.
    /// Versioned models require a keyed update with an expected revision.
    /// Registered resources and required-audit models use service commands.
    pub async fn update_where<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        values: Vec<Assignment<M>>,
    ) -> Result<u64> {
        self.require_write()?;
        let result = self
            .prepare(query)?
            .update_where_on(&mut self.inner, values)
            .await;
        // A caller can catch a statement error and commit. SQLite FAIL can
        // leave some rows changed. Only a successful zero count is a known no-op.
        #[cfg(feature = "cache")]
        if !matches!(result, Ok(0)) {
            self.cache_changed::<M>();
        }
        result
    }

    pub async fn update<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        id: impl RecordKey<M>,
        expected: Option<Revision>,
        values: Vec<Assignment<M>>,
    ) -> Result<M> {
        self.require_write()?;
        let query = self.prepare(query)?;
        // As with insert, the subsequent read-back can fail independently.
        #[cfg(feature = "cache")]
        self.cache_changed::<M>();
        query
            .update_on(&mut self.inner, id.into(), expected, values)
            .await
    }

    pub async fn delete<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        id: impl RecordKey<M>,
        expected: Option<Revision>,
    ) -> Result<()> {
        self.require_write()?;
        let query = self.prepare(query)?;
        let id: M::Id = id.into();
        #[cfg(feature = "cache")]
        self.cache_changed::<M>();
        #[cfg(feature = "images")]
        if let Some(media) = &self.media {
            // A caller can cancel or catch an error between the two writes.
            // Never let it commit a deletion with the attachment still live.
            self.rollback_only = true;
            let result = query.delete_on(&mut self.inner, id, expected).await;
            if result.is_ok() {
                media
                    .detach(&mut self.inner, M::TABLE, id.object_id())
                    .await?;
            }
            self.rollback_only = false;
            return result;
        }
        query.delete_on(&mut self.inner, id, expected).await
    }

    /// An unrecovered database abort cannot count as a successful commit,
    /// even if the caller handled the statement error. Use a savepoint for
    /// operations that may fail without aborting the surrounding work.
    pub async fn commit(self) -> Result<()> {
        if self.requires_rollback() || self.active_savepoint.is_some() {
            self.inner.rollback().await?;
            return Err(Error::Storage);
        }
        let _mutation = self.write_attempted.then(super::current::Mutation::start);
        #[cfg(feature = "cache")]
        let inner = crate::cache::flush(self.inner, self.cache_changes).await?;
        #[cfg(not(feature = "cache"))]
        let inner = self.inner;
        inner
            .commit()
            .await
            .map_err(|err| crate::deadline::interruption(&err).unwrap_or(Error::CommitUnknown))?;
        savepoint::run_callbacks(self.callbacks);
        Ok(())
    }

    pub async fn rollback(self) -> Result<()> {
        Ok(self.inner.rollback().await?)
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[tokio::test]
async fn read_only_transactions_reject_writes_and_locks_while_a_writer_is_active() -> Result<()> {
    use crate::data::{Filter, Key};

    #[derive(Model)]
    #[model(name = "catalog.Item", table = "catalog_item")]
    struct Item {
        id: Key<Self>,
        quantity: i64,
    }

    let root = tempfile::tempdir()?;
    let project = crate::App::new("Catalog")
        .model::<Item>()
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    assert!(!tx.is_read_only());
    let item = tx.insert(vec![Item::QUANTITY.set(5)]).await?;
    tx.commit().await?;

    let writer = app.transaction().await?;
    let mut tx = Transaction::begin(
        &app.state.pool,
        app.state.storage.clone(),
        TxMode::Read,
        None,
    )
    .await?;
    let all = QuerySet::<Item>::new(Filter::all());
    let id = item.id;
    let values = || vec![Item::QUANTITY.set(9)];
    fn forbidden<T>(result: Result<T>) {
        assert!(matches!(result, Err(Error::Forbidden)));
    }
    assert!(tx.is_read_only());
    tx.savepoint(async |inner| {
        assert!(inner.is_read_only());
        forbidden(inner.after_commit(|| panic!("read-only hook")));
        forbidden(inner.insert(values()).await);
        Ok(())
    })
    .await?;
    assert_eq!(tx.one(&all).await?.quantity, 5);
    forbidden(tx.lock(&all, id).await);
    forbidden(tx.lock_one(&all).await);
    forbidden(tx.lock_many(&all, &[id]).await);
    forbidden(tx.insert(values()).await);
    forbidden(tx.insert_resource(values()).await);
    forbidden(tx.insert_many(vec![values()]).await);
    forbidden(tx.update(&all, id, None, values()).await);
    forbidden(tx.set_many(&all, Item::QUANTITY, vec![(id, 9)]).await);
    forbidden(tx.delete(&all, id, None).await);
    assert_eq!(tx.get(&all, id).await?.quantity, 5);
    tx.commit().await?;
    writer.rollback().await?;
    app.close().await;
    Ok(())
}
