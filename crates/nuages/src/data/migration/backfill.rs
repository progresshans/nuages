//! Operator-only, restartable data expansion. A nullable destination is
//! already part of installed history. The rows themselves record progress,
//! so a lost cursor or an uncertain commit can be replayed without a ledger.
use super::{History, diagnostic_id, schema::ident, upgrade};
use crate::{
    Error, Project, Result,
    data::{Kind, Model, ObjectId},
    db::{self, Conn, Dialect, Pool, Statement, Tx},
};
use sha2::{Digest, Sha256};
use std::any::TypeId;

#[cfg(test)]
pub(super) mod tests;

// Version the conversion and reconciliation rules independently of DDL.
const VERSION: u32 = 1;
// Keep each statement below even SQLite's historical 999 parameter limit.
// Larger operator-selected batches use several statements in one transaction.
const WINDOW: u32 = 900;

/// A requested copy of a required integer to a nullable integer or decimal
/// string on the same row. It never adds a column or removes the source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Backfill {
    model: String,
    from: String,
    to: String,
    rust_type: Option<TypeId>,
}

impl Backfill {
    pub fn copy<M: Model>(from: &str, to: &str) -> Self {
        Self {
            rust_type: Some(TypeId::of::<M>()),
            ..Self::named(M::NAME, from, to)
        }
    }

    /// Resolve an exact registered model name for a trusted operator command.
    /// No SQL fragments, lookup paths or application callbacks are accepted.
    pub fn named(model: &str, from: &str, to: &str) -> Self {
        Self {
            model: model.into(),
            from: from.into(),
            to: to.into(),
            rust_type: None,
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
        let from = upgrade::non_key(table, source.column)?;
        let to = upgrade::non_key(table, target.column)?;
        if !to.nullable || !upgrade::fits_copy(from, to) {
            return Err(Error::Schema("copy needs a required integer and a nullable integer of sufficient range or text of at least 20 characters".into()));
        }
        let key = table.column("id")?.kind;
        // The tip transitively identifies every predecessor. Bind the
        // conversion expressions too, including canonical decimal spelling.
        let expressions = [Dialect::Sqlite, Dialect::Postgres, Dialect::MySql]
            .map(|driver| upgrade::copy_expression(driver, source.column, to.kind));
        let rule = serde_json::to_vec(&(
            "nuages.backfill.copy",
            VERSION,
            &previous,
            (&self.model, &self.from, &self.to),
            &table.name,
            key,
            from,
            to,
            expressions,
        ))?;
        let plan = BackfillPlan {
            request: self.clone(),
            table: table.name.clone(),
            source: source.column,
            target: target.column,
            key,
            kind: to.kind,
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
    target: &'static str,
    key: Kind,
    kind: Kind,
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

impl Project {
    /// Prepare a data operation from local, recorded storage definitions.
    /// Execution and status additionally verify the installed DB catalog.
    pub fn backfill(&self, request: &Backfill) -> Result<BackfillPlan> {
        request.prepare(self).map(|(plan, _)| plan)
    }

    /// Visit at most `limit` rows in primary key order after an exclusive cursor.
    /// Each step is one transaction. Only NULL targets are populated. A row
    /// with a different value aborts the whole step and reports its original key.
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
    /// necessary. Retire any old writers before the cutover check.
    pub async fn backfill_status(&self, plan: &BackfillPlan) -> Result<BackfillStatus> {
        self.with_backfill(plan, false, async |tx| plan.status(tx).await)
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
        let result = async {
            let mut tx = history.begin_backfill(&pool, write).await?;
            let result = work(&mut tx).await;
            if write && result.is_ok() {
                tx.commit().await.map_err(|_| Error::CommitUnknown)?;
            } else {
                tx.rollback().await?;
            }
            result
        }
        .await;
        pool.close().await;
        result
    }
}

impl History {
    async fn begin_backfill(self, pool: &Pool, write: bool) -> Result<Tx> {
        #[cfg(feature = "mysql")]
        #[allow(irrefutable_let_patterns)]
        if let Pool::MySql(p) = pool {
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
        match &mut *tx {
            #[cfg(feature = "sqlite")]
            Conn::Sqlite(c) => self.check_backfill_sqlite(c.maintenance()?).await?,
            #[cfg(feature = "postgres")]
            Conn::Postgres(c) => self.check_backfill_pg(c.maintenance()?).await?,
            #[cfg(feature = "mysql")]
            Conn::MySql(_) => return Err(Error::Internal),
            Conn::Interrupted(_, reason) => return Err((*reason).into()),
        }
        Ok(tx)
    }
}

fn bind_key(statement: &mut Statement, key: ObjectId) {
    match key {
        ObjectId::Integer(id) => statement.push_bind(id.get()),
        ObjectId::Uuid(id) => statement.push_bind(id.to_string()),
    };
}

fn selected(mut query: Statement, keys: &[ObjectId]) -> Statement {
    query.push(" AND id IN (");
    for (i, key) in keys.iter().copied().enumerate() {
        if i > 0 {
            query.push(",");
        }
        bind_key(&mut query, key);
    }
    query.push(")");
    query
}

impl BackfillPlan {
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
    pub fn version(&self) -> u32 {
        VERSION
    }
    pub fn migration_id(&self) -> usize {
        self.migration
    }

    async fn window(
        &self,
        tx: &mut Tx,
        after: Option<ObjectId>,
        limit: u32,
    ) -> Result<Vec<ObjectId>> {
        let mut sql = db::query(format!("SELECT id FROM {}", ident(&self.table)));
        if let Some(key) = after {
            sql.push(" WHERE id > ");
            bind_key(&mut sql, key);
        }
        // Lock only this bounded set. A concurrent worker can rediscover a
        // row after waiting, but cannot replace a previously written value.
        sql.push(" ORDER BY id LIMIT ")
            .push_bind(i64::from(limit))
            .push(tx.dialect().for_update());
        sql.fetch_all(tx)
            .await?
            .iter()
            .map(|row| diagnostic_id(row, 0, self.key))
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
        let expression = upgrade::copy_expression(tx.dialect(), self.source, self.kind);
        let update = format!("UPDATE {table} SET {target}={expression} WHERE {target} IS NULL");
        let check =
            format!("SELECT id FROM {table} WHERE ({target} IS NULL OR {target}<>{expression})");
        let mut scanned = 0;
        let mut filled = 0;
        while scanned < limit {
            let size = WINDOW.min(limit - scanned);
            let keys = self.window(tx, after, size).await?;
            if !keys.is_empty() {
                filled += selected(db::query(update.clone()), &keys)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                let mut verify = selected(db::query(check.clone()), &keys);
                verify.push(" ORDER BY id LIMIT 1");
                if let Some(row) = verify.fetch_optional(&mut *tx).await? {
                    let key = diagnostic_id(&row, 0, self.key)?;
                    return Err(Error::Schema(format!(
                        "backfill mismatch on {} at id {key}. Reconcile {} and {} before retrying",
                        self.table, self.request.from, self.request.to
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

    async fn status(&self, tx: &mut Tx) -> Result<BackfillStatus> {
        let target = ident(self.target);
        let expr = upgrade::copy_expression(tx.dialect(), self.source, self.kind);
        let mut count = format!("COUNT(CASE WHEN {target} IS NULL THEN 1 END)");
        if tx.dialect() == Dialect::MySql {
            count = format!("CAST({count} AS SIGNED)");
        }
        let row = db::query(format!(
            "SELECT {count}, MIN(CASE WHEN {target}<>{expr} THEN id END) FROM {}",
            ident(&self.table)
        ))
        .fetch_one(tx)
        .await?;
        let pending = u64::try_from(row.try_get::<i64>(0)?).map_err(|_| Error::Storage)?;
        let first_mismatch = if row.is_null(1)? {
            None
        } else {
            Some(diagnostic_id(&row, 1, self.key)?)
        };
        Ok(BackfillStatus {
            pending,
            first_mismatch,
        })
    }
}
