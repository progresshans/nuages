use super::{Assignment, Error, Model, Result, Transaction, query::Unique};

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
}
