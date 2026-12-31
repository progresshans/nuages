//! Operator-only, restartable data expansion. A nullable destination is
//! already part of installed history. The rows themselves record progress,
//! so a lost cursor or an uncertain commit can be replayed without a ledger.
mod arithmetic;
mod checkpoint;
mod storage;
pub use checkpoint::BackfillResume;

use super::{History, diagnostic_id, schema::ident, upgrade};
use crate::{
    Error, Project, Result,
    data::{Kind, Model, ObjectId},
    db::{self, Conn, Dialect, Pool, Statement, Tx},
};
use arithmetic::{Calculation, Operator};
use sha2::{Digest, Sha256};
use std::any::TypeId;
use storage::{Expressions, Operation};

#[cfg(test)]
pub(super) mod tests;

// Version the conversion and reconciliation rules independently of DDL.
const COPY_VERSION: u32 = 1;
const ARITHMETIC_VERSION: u32 = 2;
const STORAGE_VERSION: u32 = 3;
const DIALECTS: [Dialect; 3] = [Dialect::Sqlite, Dialect::Postgres, Dialect::MySql];
// Keep each statement below even SQLite's historical 999 parameter limit.
// Larger operator-selected batches use several statements in one transaction.
const WINDOW: u32 = 900;

/// Populate an existing nullable column from one or two required source fields
/// on the same row. The source columns are never modified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Backfill {
    model: String,
    from: String,
    calculation: Option<(Operator, String)>,
    to: String,
    rust_type: Option<TypeId>,
}

impl Backfill {
    /// Copy to an integer of sufficient range or its exact decimal spelling.
    /// To change a bool, date, clock, UTC instant or decimal between portable
    /// and native storage, declare the same logical type in the destination.
    /// The source must be required, the destination nullable. Scale and
    /// precision cannot change as part of a storage copy.
    pub fn copy<M: Model>(from: &str, to: &str) -> Self {
        Self {
            rust_type: Some(TypeId::of::<M>()),
            ..Self::named(M::NAME, from, to)
        }
    }

    /// Add two distinct required integers into a nullable integer.
    pub fn sum<M: Model>(left: &str, right: &str, to: &str) -> Self {
        Self {
            rust_type: Some(TypeId::of::<M>()),
            ..Self::named_sum(M::NAME, left, right, to)
        }
    }

    /// Multiply two distinct required integers into a nullable integer.
    pub fn product<M: Model>(left: &str, right: &str, to: &str) -> Self {
        Self {
            rust_type: Some(TypeId::of::<M>()),
            ..Self::named_product(M::NAME, left, right, to)
        }
    }

    /// Resolve an exact registered model name for a trusted operator command.
    /// No SQL fragments, lookup paths or application callbacks are accepted.
    pub fn named(model: &str, from: &str, to: &str) -> Self {
        Self {
            model: model.into(),
            from: from.into(),
            calculation: None,
            to: to.into(),
            rust_type: None,
        }
    }

    /// Resolve a sum by the registered model and field names.
    pub fn named_sum(model: &str, left: &str, right: &str, to: &str) -> Self {
        Self {
            calculation: Some((Operator::Sum, right.into())),
            ..Self::named(model, left, to)
        }
    }

    /// Resolve a product by the registered model and field names.
    pub fn named_product(model: &str, left: &str, right: &str, to: &str) -> Self {
        Self {
            calculation: Some((Operator::Product, right.into())),
            ..Self::named(model, left, to)
        }
    }

    fn prepare(&self, project: &Project) -> Result<(BackfillPlan, History)> {
        let (registered, protected, fields) = project.backfill_model(&self.model)?;
        if self.rust_type.is_some_and(|ty| ty != registered) {
            return Err(Error::Schema(
                "the backfill model differs from the registered type".into(),
            ));
        }
        let field = |name: &str| {
            fields.iter().find(|f| f.name == name).ok_or_else(|| {
                Error::Schema(format!("unknown backfill field {}.{name}", self.model))
            })
        };
        let source = field(&self.from)?;
        let target = field(&self.to)?;
        // A maintenance update must not bypass a resource's visible edit
        // contract, row policy, required audit or version checks.
        if protected && (target.readable || target.create || target.update) {
            return Err(Error::Schema(
                "a mounted or audited model requires a private backfill destination".into(),
            ));
        }
        let history = project.migrations().ready()?;
        let previous = history
            .previous()
            .ok_or_else(|| Error::Schema("record migrations before backfilling".into()))?;
        let table = history
            .latest
            .models
            .get(&self.model)
            .ok_or(Error::Internal)?;
        let from = upgrade::scalar(table, source.column)?;
        let to = upgrade::scalar(table, target.column)?;
        if to.generated.is_some() {
            return Err(Error::Schema(
                "a generated column cannot receive a backfill".into(),
            ));
        }
        let key = table.scalar_id()?.kind;
        // The tip transitively identifies every predecessor. Bind the
        // exact conversion and range checks on each supported engine.
        let (operation, rule) = if let Some((operator, right)) = &self.calculation {
            let right_column = field(right)?.column;
            let other = upgrade::non_key(table, right_column)?;
            if from.name == other.name
                || [from, other]
                    .iter()
                    .any(|c| c.kind != Kind::Integer || c.nullable)
                || to.kind != Kind::Integer
                || !to.nullable
            {
                return Err(Error::Schema("sum and product need two distinct required integer fields and a nullable integer destination".into()));
            }
            let calculation = Calculation {
                operator: *operator,
                right: right_column,
                minimum: to.min.unwrap_or(i64::MIN),
            };
            let expressions = DIALECTS.map(|driver| calculation.sql(driver, source.column));
            let rule = serde_json::to_vec(&(
                "nuages.backfill.arithmetic",
                ARITHMETIC_VERSION,
                operator,
                &previous,
                (&self.model, &self.from, right, &self.to),
                &table.name,
                key,
                from,
                other,
                to,
                expressions,
            ))?;
            (Operation::Arithmetic(calculation), rule)
        } else if from.native != to.native {
            let operation = Operation::storage(from, to)?;
            // Fingerprints include all dialects, even on SQLite. MySQL has
            // no matching DECIMAL storage above scale 30. Leave its slot
            // empty without blocking a legal PostgreSQL/SQLite transfer.
            // Some serializes exactly like the original v3 expression.
            let expressions = DIALECTS
                .into_iter()
                .map(|engine| {
                    if engine == Dialect::MySql
                        && matches!(from.kind, Kind::WideDecimal { scale: 31.., .. })
                    {
                        Ok(None)
                    } else {
                        operation
                            .sql(engine, source.column, target.column)
                            .map(Some)
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            let rule = serde_json::to_vec(&(
                "nuages.backfill.storage",
                STORAGE_VERSION,
                &previous,
                (&self.model, &self.from, &self.to),
                &table.name,
                key,
                from,
                to,
                expressions,
            ))?;
            (operation, rule)
        } else {
            if !to.nullable || !upgrade::fits_copy(from, to) {
                return Err(Error::Schema("copy needs a required integer and a nullable integer of sufficient range or text of at least 20 characters".into()));
            }
            // Preserve the original v1 serialization including the exact
            // position and spelling of all copy expressions.
            let expressions =
                DIALECTS.map(|driver| upgrade::copy_expression(driver, source.column, to.kind));
            let rule = serde_json::to_vec(&(
                "nuages.backfill.copy",
                COPY_VERSION,
                &previous,
                (&self.model, &self.from, &self.to),
                &table.name,
                key,
                from,
                to,
                expressions,
            ))?;
            (Operation::Copy(to.kind), rule)
        };
        let plan = BackfillPlan {
            request: self.clone(),
            table: table.name.clone(),
            source: source.column,
            operation,
            target: target.column,
            native_key: table.column("id")?.native,
            key,
            migration: previous.id,
            fingerprint: hex::encode(Sha256::digest(rule)),
        };
        Ok((plan, history))
    }
}

/// An immutable, schema-bound operation. Retain the fingerprint alongside the
/// continuation key. On restart compare it with the newly prepared plan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackfillPlan {
    request: Backfill,
    table: String,
    source: &'static str,
    operation: Operation,
    target: &'static str,
    key: Kind,
    native_key: bool,
    migration: usize,
    fingerprint: String,
}

/// Progress for one committed range. A missing next key ends this pass only.
/// A complete status check is required before changing readers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BackfillStep {
    pub scanned: u64,
    pub filled: u64,
    pub next: Option<ObjectId>,
}

/// One consistent full-table observation, including keys behind a cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BackfillStatus {
    pub pending: u64,
    pub first_mismatch: Option<ObjectId>,
}

impl BackfillStatus {
    pub fn is_complete(&self) -> bool {
        self.pending == 0 && self.first_mismatch.is_none()
    }
}

/// Progress in one database snapshot, independent of any saved cursor.
/// `matched` includes values already kept in sync by the application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct BackfillProgress {
    pub total: u64,
    pub matched: u64,
    pub pending: u64,
    pub mismatched: u64,
    pub first_mismatch: Option<ObjectId>,
}

impl BackfillProgress {
    pub fn is_complete(&self) -> bool {
        self.pending == 0 && self.mismatched == 0
    }
}

impl Project {
    /// Prepare a data operation from local, recorded storage definitions.
    /// Execution and status additionally verify the installed DB catalog.
    pub fn backfill(&self, request: &Backfill) -> Result<BackfillPlan> {
        request.prepare(self).map(|(plan, _)| plan)
    }

    /// Visit at most `limit` rows in primary key order after an exclusive cursor.
    /// Each step is one transaction. Only NULL targets are populated. A row
    /// with a different value or an out-of-range result aborts the whole
    /// step and reports the original key. Locks protect the source values
    /// from the preflight check through the final comparison.
    ///
    /// This trusted operation covers every organization. Like a schema migration,
    /// it does not run request policy, increment revisions, audit or send notices.
    /// Keep the target private on mounted/audited models. Deploy dual writes
    /// before copying and keep custom permissions and views independent of
    /// the target until reconciliation. Future writes are not synchronized.
    pub async fn backfill_step(
        &self,
        plan: &BackfillPlan,
        after: Option<ObjectId>,
        limit: u32,
    ) -> Result<BackfillStep> {
        if limit == 0 {
            return Err(Error::Invalid("backfill limit"));
        }
        if let Some(cursor) = after
            && !matches!(
                (plan.key, cursor),
                (Kind::Key, ObjectId::Integer(_)) | (Kind::UuidKey, ObjectId::Uuid(_))
            )
        {
            return Err(Error::Invalid("backfill cursor"));
        }
        self.with_backfill(plan, true, async |tx| plan.fill(tx, after, limit).await)
            .await
    }

    /// Reconcile all rows in one read snapshot. A late insert with a smaller
    /// UUID is still counted. Fix conflicts and restart a pass from None when
    /// necessary. Retire any old writers before the cutover check. A result
    /// outside the destination range is an error, even for a non-NULL row.
    pub async fn backfill_status(&self, plan: &BackfillPlan) -> Result<BackfillStatus> {
        let observed = self.backfill_progress(plan).await?;
        Ok(BackfillStatus {
            pending: observed.pending,
            first_mismatch: observed.first_mismatch,
        })
    }

    /// Count matching, pending and conflicting rows in a single statement.
    /// This scans the whole destination, even after a previously complete pass.
    pub async fn backfill_progress(&self, plan: &BackfillPlan) -> Result<BackfillProgress> {
        self.with_backfill(plan, false, async |tx| plan.progress(tx).await)
            .await
    }

    async fn with_backfill<T>(
        &self,
        plan: &BackfillPlan,
        write: bool,
        work: impl AsyncFnOnce(&mut Tx) -> Result<T>,
    ) -> Result<T> {
        let (current, history) = plan.request.prepare(self)?;
        if current != *plan {
            return Err(Error::Schema(
                "backfill history or conversion changed. Review a new plan before continuing"
                    .into(),
            ));
        }
        let pool = self.backfill_pool().await?;
        // Status, resume and mutation can compose several of these operations.
        // Bound the suspended state per chunk, not per row. Dropping the
        // caller still drops the in-flight transaction and its migration lock.
        let result = Box::pin(async {
            let mut tx = Box::pin(history.begin_backfill(&pool, write)).await?;
            let result = work(&mut tx).await;
            if write && result.is_ok() {
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
            } else {
                tx.rollback().await?;
            }
            result
        })
        .await;
        pool.close().await;
        result
    }
}

impl History {
    async fn begin_backfill(self, pool: &Pool, write: bool) -> Result<Tx> {
        #[cfg(feature = "mysql")]
        #[allow(irrefutable_let_patterns)]
        if let Pool::MySql(p, _) = pool {
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            self.check_backfill_mysql(&mut conn).await?;
            return Ok(Tx::begin_locked_mysql(conn).await?);
        }
        let mut tx = if write {
            pool.begin_write().await?
        } else {
            pool.begin().await?
        };
        let checked: Result<()> = match &mut *tx {
            #[cfg(feature = "sqlite")]
            Conn::Sqlite(c) => self.check_backfill_sqlite(c.maintenance()?).await,
            #[cfg(feature = "postgres")]
            Conn::Postgres(c) => self.check_backfill_pg(c.maintenance()?).await,
            #[cfg(feature = "mysql")]
            Conn::MySql(_) => Err(Error::Internal),
            Conn::Interrupted(_, reason) => Err((*reason).into()),
        };
        checked.map(|()| tx)
    }
}

fn selected(mut query: Statement, keys: &[ObjectId], driver: Dialect, native: bool) -> Statement {
    query.push(" AND id IN (");
    for (i, key) in keys.iter().copied().enumerate() {
        if i > 0 {
            query.push(",");
        }
        super::super::query::bind_key(&mut query, key, driver, native);
    }
    query.push(")");
    query
}

impl BackfillPlan {
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub fn version(&self) -> u32 {
        match self.operation {
            Operation::Copy(_) => COPY_VERSION,
            Operation::Arithmetic(_) => ARITHMETIC_VERSION,
            Operation::Storage { .. } => STORAGE_VERSION,
        }
    }
    pub fn migration_id(&self) -> usize {
        self.migration
    }

    fn range_error(&self, id: ObjectId) -> Error {
        if let Operation::Storage { kind, .. } = self.operation {
            return Error::Schema(format!(
                "cannot copy {}.{} to {} at id {id}: value outside the native {kind:?} storage range",
                self.table, self.source, self.target
            ));
        }
        let minimum = match self.operation {
            Operation::Arithmetic(c) if c.minimum != i64::MIN => {
                format!(" of at least {}", c.minimum)
            }
            _ => String::new(),
        };
        Error::Schema(format!(
            "backfill overflow or range violation on {}.{} at id {id}. Expected a signed 64-bit integer{minimum}",
            self.table, self.target
        ))
    }

    async fn window(
        &self,
        tx: &mut Tx,
        after: Option<ObjectId>,
        limit: u32,
        invalid: Option<&str>,
    ) -> Result<Vec<ObjectId>> {
        let mut sql = db::query("SELECT id");
        if let Some(invalid) = invalid {
            sql.push(format!(", CASE WHEN {invalid} THEN id END"));
        }
        sql.push(" FROM ").push(ident(&self.table));
        if let Some(key) = after {
            sql.push(" WHERE id > ");
            super::super::query::bind_key(&mut sql, key, tx.dialect(), self.native_key);
        }
        // Lock only this bounded set. A concurrent worker can rediscover a
        // row after waiting, but cannot replace a previously written value.
        sql.push(" ORDER BY id LIMIT ")
            .push_bind(i64::from(limit))
            .push(tx.dialect().for_update());
        sql.fetch_all(tx)
            .await?
            .iter()
            .map(|row| {
                let id = diagnostic_id(row, 0, self.key)?;
                if invalid.is_some() && !row.is_null(1)? {
                    return Err(self.range_error(id));
                }
                Ok(id)
            })
            .collect()
    }

    async fn fill(
        &self,
        tx: &mut Tx,
        mut after: Option<ObjectId>,
        limit: u32,
    ) -> Result<BackfillStep> {
        let table = ident(&self.table);
        let target = ident(self.target);
        let Expressions {
            assignment,
            different,
            invalid,
        } = self.operation.sql(tx.dialect(), self.source, self.target)?;
        let update = format!("UPDATE {table} SET {target}={assignment} WHERE {target} IS NULL");
        let check = format!("SELECT id FROM {table} WHERE ({target} IS NULL OR {different})");
        let mut scanned = 0;
        let mut filled = 0;
        while scanned < limit {
            let size = WINDOW.min(limit - scanned);
            let keys = self.window(tx, after, size, invalid.as_deref()).await?;
            if !keys.is_empty() {
                filled += selected(
                    db::query(update.clone()),
                    &keys,
                    tx.dialect(),
                    self.native_key,
                )
                .execute(&mut *tx)
                .await?
                .rows_affected();
                let mut verify = selected(
                    db::query(check.clone()),
                    &keys,
                    tx.dialect(),
                    self.native_key,
                );
                verify.push(" ORDER BY id LIMIT 1");
                if let Some(row) = verify.fetch_optional(&mut *tx).await? {
                    let key = diagnostic_id(&row, 0, self.key)?;
                    let mut sources = self.request.from.clone();
                    if let Some((op, right)) = &self.request.calculation {
                        sources.push_str(&format!(" {} {right}", op.symbol()));
                    }
                    return Err(Error::Schema(format!(
                        "backfill mismatch on {} at id {key}. Reconcile {sources} and {} before retrying",
                        self.table, self.request.to
                    )));
                }
            }
            scanned += keys.len() as u32;
            if keys.len() < size as usize {
                after = None;
                break;
            }
            after = keys.last().copied();
        }
        Ok(BackfillStep {
            scanned: u64::from(scanned),
            filled,
            next: after,
        })
    }

    async fn progress(&self, tx: &mut Tx) -> Result<BackfillProgress> {
        let target = ident(self.target);
        let Expressions {
            different, invalid, ..
        } = self.operation.sql(tx.dialect(), self.source, self.target)?;
        let id = super::super::native::aggregate_key(tx.dialect(), self.native_key);
        let preflight = invalid
            .as_ref()
            .map(|guard| format!(", MIN(CASE WHEN {guard} THEN {id} END)"))
            .unwrap_or_default();
        let count = |value: &str| {
            if tx.dialect() == Dialect::MySql {
                format!("CAST(COUNT({value}) AS SIGNED)")
            } else {
                format!("COUNT({value})")
            }
        };
        let conflict = format!("CASE WHEN {different} THEN {id} END");
        let row = db::query(format!(
            "SELECT {}, {}, {}, MIN({conflict}){preflight} FROM {}",
            count("*"),
            count(&format!("CASE WHEN {target} IS NULL THEN 1 END")),
            count(&conflict),
            ident(&self.table)
        ))
        .fetch_one(tx)
        .await?;
        if invalid.is_some() && !row.is_null(4)? {
            return Err(self.range_error(diagnostic_id(&row, 4, self.key)?));
        }
        let rows =
            |index: usize| u64::try_from(row.try_get::<i64>(index)?).map_err(|_| Error::Storage);
        let total = rows(0)?;
        let pending = rows(1)?;
        let mismatched = rows(2)?;
        let matched = total
            .checked_sub(pending)
            .and_then(|n| n.checked_sub(mismatched))
            .ok_or(Error::Storage)?;
        let first_mismatch = if row.is_null(3)? {
            None
        } else {
            Some(diagnostic_id(&row, 3, self.key)?)
        };
        Ok(BackfillProgress {
            total,
            matched,
            pending,
            mismatched,
            first_mismatch,
        })
    }
}
