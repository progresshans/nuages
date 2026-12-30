//! Set operations for the validated through handle. Only bound keys and
//! registered columns reach the statements below.
use super::{
    Assignment, Conn, Field, Model, Node, ObjectId, QuerySet, RecordKey, Row, Sql, Store,
    batch::{GROUP_BINDS, insert_many},
    bind_key, db, ident,
    relations::batch_width,
};
use crate::{Error, Result};
use std::{collections::BTreeSet, marker::PhantomData};

pub(super) fn restrict_keys(
    sql: &mut Sql,
    dialect: super::Dialect,
    column: &Field,
    ids: &[ObjectId],
) {
    sql.push(" AND q0.")
        .push(ident(column.column))
        .push(" IN (");
    for (i, &key) in ids.iter().enumerate() {
        if i > 0 {
            sql.push(",");
        }
        bind_key(sql, key, dialect, column.native);
    }
    sql.push(")");
}

impl<M: Model> QuerySet<M> {
    /// Keys arrive in canonical order without duplicates. Project only the
    /// key even when a parent or target has large text or document columns.
    pub(in crate::data) async fn lock_link_keys(
        &self,
        db: &mut Conn,
        keys: &[ObjectId],
    ) -> Result<()> {
        let dialect = db.dialect();
        // A parent or target predicate can reference another scoped model.
        // Validate its scope even for an empty set.
        if keys.is_empty() {
            self.select_sql(dialect, "SELECT q0.id")?;
            return Ok(());
        }
        let mut remaining = keys;
        while !remaining.is_empty() {
            let mut sql = self.select_sql(dialect, "SELECT q0.id")?;
            let width = batch_width(dialect, sql.bind_count())?.min(remaining.len());
            let (batch, next) = remaining.split_at(width);
            restrict_keys(&mut sql, dialect, M::field("id")?, batch);
            sql.push(" ORDER BY q0.id").push(dialect.for_update());
            if sql.fetch_all(&mut *db).await?.len() != batch.len() {
                return Err(Error::NotFound);
            }
            remaining = next;
        }
        Ok(())
    }

    pub(in crate::data) async fn link_targets<T: Model>(
        &self,
        db: &mut Conn,
        column: &Field,
        subset: Option<&[ObjectId]>,
    ) -> Result<BTreeSet<ObjectId>> {
        let mut targets = BTreeSet::new();
        let dialect = db.dialect();
        let field = ident(column.column);
        // The link query binds only its owner and optional organization.
        // Add/remove examine only requested links. Replace reads the full set.
        let batches = subset
            .into_iter()
            .flat_map(|ids| ids.chunks(GROUP_BINDS).map(Some));
        for batch in batches.chain(subset.is_none().then_some(None)) {
            let mut sql = db::query(format!("SELECT q0.{field} FROM {} AS q0", ident(M::TABLE)));
            self.predicates(&mut sql, dialect)?;
            if let Some(keys) = batch {
                restrict_keys(&mut sql, dialect, column, keys);
            }
            sql.push(format!(" ORDER BY q0.{field}"))
                .push(dialect.for_update());
            sql.stream(
                &mut *db,
                |row| T::Id::read(&Row(row), column.column).map(|key| key.object_id()),
                |key| {
                    let inserted = targets.insert(key);
                    std::future::ready(if inserted {
                        Ok(())
                    } else {
                        Err(Error::Storage)
                    })
                },
            )
            .await?;
        }
        Ok(targets)
    }

    pub(in crate::data) async fn unlink(
        &self,
        db: &mut Conn,
        column: &Field,
        targets: &[ObjectId],
    ) -> Result<()> {
        for batch in targets.chunks(GROUP_BINDS) {
            let mut sql = db::query(format!("DELETE FROM {} AS q0", ident(M::TABLE)));
            self.write_predicates(&mut sql, db.dialect())?;
            restrict_keys(&mut sql, db.dialect(), column, batch);
            if sql.execute(&mut *db).await?.rows_affected() != batch.len() as u64 {
                return Err(Error::Storage);
            }
        }
        Ok(())
    }

    pub(in crate::data) async fn link(
        &self,
        db: &mut Conn,
        from: &'static Field,
        owner: ObjectId,
        to: &'static Field,
        target_ids: impl Iterator<Item = ObjectId>,
    ) -> Result<usize> {
        let rows = target_ids
            .map(|id| {
                vec![
                    Assignment::<M>(from, Node::Literal(owner.scalar()), PhantomData),
                    Assignment::<M>(to, Node::Literal(id.scalar()), PhantomData),
                ]
            })
            .collect();
        insert_many(db, rows, self.source.organization).await
    }
}
