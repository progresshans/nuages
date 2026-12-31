use super::{
    Assignment, Dialect, Error, Model, QuerySet, Result, Transaction,
    query::{self, Unique, clock::WriteTime},
};
use crate::data::{Filter, Selection};

/// How to handle an existing target of [Transaction::insert_many_on_conflict].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OnConflict {
    /// Keep the stored row as it is.
    Ignore,
    /// Assign the supplied non-key fields. Not available for versioned rows.
    Update,
}

impl Transaction {
    /// Return a locked row and whether this call created it. Pass one non-NULL
    /// value per column of a declared unique key, omitting the current scope.
    /// Defaults apply only to a new row. Generated IDs stay database-owned.
    /// A collision on a different key without a matching row is an error.
    pub async fn get_or_create<M: Model>(
        &mut self,
        key: impl IntoIterator<Item = Assignment<M>>,
        defaults: impl IntoIterator<Item = Assignment<M>>,
    ) -> Result<(M, bool)> {
        self.by_unique(key, defaults, false).await
    }

    /// Insert the key and values if missing, or update only those values on
    /// the matching locked row. Return the stored row and whether it was
    /// created. Versioned models require [Self::update] with a revision.
    pub async fn update_or_create<M: Model>(
        &mut self,
        key: impl IntoIterator<Item = Assignment<M>>,
        values: impl IntoIterator<Item = Assignment<M>>,
    ) -> Result<(M, bool)> {
        self.by_unique(key, values, true).await
    }

    async fn by_unique<M: Model>(
        &mut self,
        key: impl IntoIterator<Item = Assignment<M>>,
        values: impl IntoIterator<Item = Assignment<M>>,
        update: bool,
    ) -> Result<(M, bool)> {
        self.require_write()?;
        self.authorize::<M>()?;
        let mut row = key.into_iter().collect::<Vec<_>>();
        let target = Unique::new(row.iter().map(Assignment::field).collect(), update)?;
        row.extend(values);
        self.write_unique(&target, row).await
    }

    async fn write_unique<M: Model>(
        &mut self,
        target: &Unique<M>,
        mut row: Vec<Assignment<M>>,
    ) -> Result<(M, bool)> {
        let lookup = target.lookup(&row)?;
        let current = match self.lock_one(&lookup).await {
            Ok(found) => found,
            Err(Error::NotFound) => {
                // A concurrent creator may win after the missing-row read.
                // A PostgreSQL duplicate aborts the statement's transaction;
                // restore this exact savepoint before rereading the same key.
                let insert = if target.update {
                    row.clone()
                } else {
                    std::mem::take(&mut row)
                };
                match self.savepoint(async |tx| tx.insert(insert).await).await {
                    Ok(created) => return Ok((created, true)),
                    Err(Error::Duplicate) => match self.lock_one(&lookup).await {
                        Err(Error::NotFound) => return Err(Error::Duplicate),
                        result => result?,
                    },
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };
        if !target.update {
            return Ok((current, false));
        }
        row.retain(|a| !target.is_key(a.field()));
        let updated = self
            .savepoint(async |tx| tx.update(&lookup, current.id(), None, row).await)
            .await?;
        Ok((updated, false))
    }
    /// Insert rows against one declared unique column or tuple. The active
    /// organization is implicit. Rows need distinct, non-NULL target values
    /// and all required insert fields. Each update writes only supplied
    /// non-key fields. Other constraint failures roll back the whole call.
    ///
    /// The count includes inserted rows and rows matched for Update (even
    /// unchanged values), never ignored rows. Generated IDs are not inferred.
    pub async fn insert_many_on_conflict<M: Model>(
        &mut self,
        rows: Vec<Vec<Assignment<M>>>,
        key: impl Selection<M>,
        action: OnConflict,
    ) -> Result<usize> {
        self.require_write()?;
        self.authorize::<M>()?;
        let mut fields = Vec::new();
        key.fields(&mut fields)?;
        let target = Unique::new(fields, action == OnConflict::Update)?;
        target.validate_batch(&rows)?;
        // Validate the scope even if the input is empty.
        let _ = QuerySet::<M>::new(Filter::all()).in_scope(self.scope)?;
        if rows.is_empty() {
            return Ok(0);
        }
        self.savepoint(async |tx| {
            let clock = WriteTime::creation::<M>()?;
            if tx.inner.dialect() == Dialect::MySql {
                // The MySQL conflict probe replays failed groups. A factory
                // must not run twice, or overwrite an existing value.
                if M::FIELDS.iter().any(|f| f.factory) {
                    let mut count = 0;
                    for row in rows {
                        let (_, created) = tx.write_unique(&target, row).await?;
                        count += usize::from(created || target.update);
                    }
                    return Ok(count);
                }
                // The fallback nests group and row savepoints inside this
                // one. Keep that driver future out of the enclosing frame,
                // with one allocation for the batch rather than per row.
                return Box::pin(tx.mysql_batch(rows, &target, clock)).await;
            }
            tx.insert_group(rows, Some(&target), clock).await
        })
        .await
    }

    // INSERT IGNORE can suppress errors unrelated to uniqueness. ON DUPLICATE
    // KEY UPDATE cannot select a key and may update another tenant's row.
    // Try a bounded, ordinary multi-row insert first. If it collides, restore
    // the group, then resolve only the declared key in the active scope.
    async fn mysql_batch<M: Model>(
        &mut self,
        rows: Vec<Vec<Assignment<M>>>,
        target: &Unique<M>,
        clock: WriteTime,
    ) -> Result<usize> {
        let width = (query::GROUP_BINDS / M::FIELDS.len()).max(1);
        let mut count = 0;
        let mut rows = rows.into_iter();
        while rows.len() > 0 {
            let group: Vec<_> = rows.by_ref().take(width).collect();
            match self
                .savepoint(async |tx| tx.insert_group(group.clone(), None, clock).await)
                .await
            {
                Ok(n) => count += n,
                Err(Error::Duplicate) => {
                    if let Some(written) = self.mysql_reconcile(target, &group).await? {
                        count += written;
                        continue;
                    }
                    for row in group {
                        let (_, created) = self.write_unique(target, row).await?;
                        count += usize::from(created || target.update);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(count)
    }

    // Return None only before changing any rows, or after a successful
    // rollback of all inserts in this attempt. Never retry an update, a
    // deadlock or an unknown outcome here.
    async fn mysql_reconcile<M: Model>(
        &mut self,
        target: &Unique<M>,
        group: &[Vec<Assignment<M>>],
    ) -> Result<Option<usize>> {
        let Some(matches) = target
            .mysql_matches(&mut self.inner, self.scope, group)
            .await?
        else {
            return Ok(None);
        };
        let mut fresh = Vec::new();
        let mut changes = Vec::new();
        for (row, matched) in group.iter().zip(matches) {
            match matched {
                None => fresh.push(row.clone()),
                Some(id) if target.update => {
                    let values = row
                        .iter()
                        .filter(|a| !target.is_key(a.field()))
                        .cloned()
                        .collect();
                    changes.push((id, None, values));
                }
                Some(_) => {}
            }
        }
        let mut written = 0;
        if !fresh.is_empty() {
            // A concurrent insert or a pair equal only under the DB
            // collation can still collide. Roll back every new row first.
            match self.savepoint(async |tx| tx.insert_many(fresh).await).await {
                Ok(n) => written = n,
                Err(Error::Duplicate) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        if !changes.is_empty() {
            // All primary keys came from the locking read. The transaction
            // reapplies its scope and checks the exact matched row count.
            written += self
                .update_many(&QuerySet::<M>::new(Filter::all()), changes)
                .await?;
        }
        Ok(Some(written))
    }
}
