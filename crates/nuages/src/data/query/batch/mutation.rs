//! Bound the SQL, not the number of rows in a command. Only the caller's
//! transaction decides whether a complete batch can commit.
use super::*;
use crate::data::query::{
    relations::{batch_width, bind_limit},
    through::restrict_keys,
};
use std::borrow::Cow;

fn version<M: Model>() -> Option<&'static Field> {
    M::FIELDS.iter().find(|field| field.kind == Kind::Revision)
}

impl<M: Model> QuerySet<M> {
    // Keys arrive in stable lock order. Check every version while holding the
    // write locks. A row outside the filter must never reveal its revision.
    // A self-referential predicate can change as earlier chunks are written.
    // Establish its membership once, before writing any of the selected rows.
    async fn batch_target(
        &self,
        conn: &mut Conn,
        keys: &[ObjectId],
        mut expected: impl Iterator<Item = Option<Revision>> + Send,
        freeze: bool,
    ) -> Result<Cow<'_, Self>> {
        if keys.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Error::Invalid("duplicate mutation key"));
        }
        if let Some(field) = version::<M>() {
            let versions = expected
                .map(|v| v.ok_or(Error::Invalid("version")))
                .collect::<Result<Vec<_>>>()?;
            let dialect = conn.dialect();
            let mut start = 0;
            let mut stale = false;
            while start < keys.len() {
                let columns = [M::field("id")?, field];
                let mut sql = self.row_selection(dialect, columns.into_iter(), &[], None)?;
                let end = (start + batch_width(dialect, sql.bind_count())?).min(keys.len());
                restrict_keys(&mut sql, dialect, M::field("id")?, &keys[start..end]);
                sql.push(" ORDER BY q0.id").push(dialect.for_update());
                let found = sql.fetch_all(&mut *conn).await?;
                if found.len() != end - start {
                    return Err(Error::NotFound);
                }
                for (i, row) in (start..end).zip(found) {
                    let row = Row(row);
                    if M::Id::read(&row, "id")?.object_id() != keys[i] {
                        return Err(Error::Storage);
                    }
                    stale |= Revision::read(&row, field.column)? != versions[i];
                }
                start = end;
            }
            if stale {
                return Err(Error::StaleVersion);
            }
        } else {
            if expected.any(|v| v.is_some()) {
                return Err(Error::Invalid("version"));
            }
            if freeze {
                self.lock_link_keys(conn, keys).await?;
            }
        }
        if freeze {
            Ok(Cow::Owned(
                QuerySet::new(Filter::all()).in_scope(self.source.organization)?,
            ))
        } else {
            Ok(Cow::Borrowed(self))
        }
    }

    pub(in crate::data) async fn update_many<V: AsRef<[Assignment<M>]> + Send + Sync>(
        &self,
        conn: &mut Conn,
        mut rows: Vec<(M::Id, Option<Revision>, V)>,
    ) -> Result<usize> {
        for (_, expected, values) in &rows {
            if expected.is_some_and(|v| v.get() == Revision::MAX) {
                return Err(Error::Invalid("version"));
            }
            validate(values.as_ref(), false)?;
        }
        rows.sort_unstable_by_key(|r| r.0.object_id());
        let keys = rows.iter().map(|r| r.0.object_id()).collect::<Vec<_>>();
        let freeze = !self.all_relations(|_, table| table != M::TABLE);
        let target = self
            .batch_target(conn, &keys, rows.iter().map(|r| r.1), freeze)
            .await?;
        let dialect = conn.dialect();
        let clock = clock::WriteTime::modification::<M>()?;
        let mut offset = 0;
        while offset < rows.len() {
            // Two binds per literal (the CASE key and the value) plus the
            // key in the WHERE clause. Expressions can introduce more binds.
            let mut n = 0;
            let mut budget = GROUP_BINDS;
            for (_, _, values) in &rows[offset..] {
                let cost = 2 * values.as_ref().len() + 1;
                if n > 0 && cost > budget {
                    break;
                }
                n += 1;
                budget = budget.saturating_sub(cost);
            }
            let sql = loop {
                let sql = target.update_chunk(
                    dialect,
                    &keys[offset..offset + n],
                    &rows[offset..offset + n],
                    clock,
                )?;
                if sql.bind_count() <= bind_limit(dialect) {
                    break sql;
                }
                if n == 1 {
                    return Err(Error::Invalid("query parameter limit"));
                }
                n /= 2;
            };
            if sql.execute(&mut *conn).await?.rows_affected() != n as u64 {
                return Err(Error::NotFound);
            }
            offset += n;
        }
        Ok(keys.len())
    }

    fn update_chunk<V: AsRef<[Assignment<M>]>>(
        &self,
        dialect: Dialect,
        keys: &[ObjectId],
        rows: &[(M::Id, Option<Revision>, V)],
        clock: clock::WriteTime,
    ) -> Result<Sql> {
        // Each column has a sparse CASE. A field omitted by one row retains
        // its old value, even when another row explicitly writes NULL.
        let mut changes = BTreeMap::new();
        for (id, _, values) in rows {
            for Assignment(field, node, _) in values.as_ref() {
                changes.entry(field.column).or_insert_with(Vec::new).push((
                    id.object_id(),
                    *field,
                    node,
                ));
            }
        }
        let mut sql = db::query("UPDATE ");
        sql.push(ident(M::TABLE)).push(" AS q0 SET ");
        for (i, (name, cases)) in changes.iter().enumerate() {
            if i != 0 {
                sql.push(", ");
            }
            let column = ident(name);
            sql.push(&column).push(" = CASE q0.id");
            for &(id, field, node) in cases {
                sql.push(" WHEN ");
                bind_key(&mut sql, id, dialect, M::field("id")?.native);
                sql.push(" THEN ");
                if field.native {
                    change::store(&mut sql, dialect, field, node)?;
                } else {
                    node.render(&mut sql, dialect, 0, field.kind)?;
                }
            }
            sql.push(" ELSE q0.").push(column).push(" END");
        }
        let wrote = clock.update::<M>(&mut sql, dialect, !changes.is_empty())?;
        if let Some(field) = version::<M>() {
            if wrote {
                sql.push(", ");
            }
            let column = ident(field.column);
            sql.push(format!("{column} = {column} + 1"));
        }
        self.write_predicates(&mut sql, dialect)?;
        restrict_keys(&mut sql, dialect, M::field("id")?, keys);
        Ok(sql)
    }

    pub(in crate::data) async fn delete_many(
        &self,
        conn: &mut Conn,
        keys: &[(M::Id, Option<Revision>)],
    ) -> Result<Vec<ObjectId>> {
        let mut sorted = keys.to_vec();
        sorted.sort_unstable_by_key(|r| r.0.object_id());
        let ids = sorted.iter().map(|r| r.0.object_id()).collect::<Vec<_>>();
        // A cascade can remove later keys and SET NULL can change the
        // original filter. Lock and check *every* requested row before the
        // first DELETE, then keep only its key and mandatory scope.
        let target = self
            .batch_target(conn, &ids, sorted.iter().map(|r| r.1), true)
            .await?;
        let mut remaining = ids.as_slice();
        while !remaining.is_empty() {
            let mut sql = target.delete_sql(conn.dialect())?;
            let width = batch_width(conn.dialect(), sql.bind_count())?.min(remaining.len());
            let (batch, rest) = remaining.split_at(width);
            restrict_keys(&mut sql, conn.dialect(), M::field("id")?, batch);
            let direct = sql.execute(&mut *conn).await?.rows_affected();
            if direct > width as u64 {
                return Err(Error::Storage);
            }
            if direct < width as u64 {
                // Drivers can omit rows removed by FK actions in this or
                // an earlier chunk. Only accept a short count if none of
                // the previously locked keys remain.
                let mut check = target.select_sql(conn.dialect(), "SELECT 1")?;
                restrict_keys(&mut check, conn.dialect(), M::field("id")?, batch);
                check.push(" LIMIT 1");
                if check.fetch_optional(&mut *conn).await?.is_some() {
                    return Err(Error::Storage);
                }
            }
            remaining = rest;
        }
        Ok(ids)
    }

    pub(in crate::data) async fn delete_where(&self, conn: &mut Conn) -> Result<u64> {
        if version::<M>().is_some() {
            return Err(Error::Invalid(
                "use a keyed delete with the expected revision",
            ));
        }
        Ok(self
            .delete_sql(conn.dialect())?
            .execute(conn)
            .await?
            .rows_affected())
    }

    fn delete_sql(&self, dialect: Dialect) -> Result<Sql> {
        let mut sql = db::query("DELETE FROM ");
        sql.push(ident(M::TABLE)).push(" AS q0");
        self.write_predicates(&mut sql, dialect)?;
        Ok(sql)
    }
}
