//! Bounded SQL statements, not a business limit on cart or batch size.
//! Work stays on a single application transaction. 900 parameters per
//! values group leaves room below even SQLite's historical 999 default
//! for the scope and common filters. The driver's own limit still applies
//! to independently supplied expressions.
use super::*;

pub(in crate::data) const GROUP_BINDS: usize = 900;

impl<M: Model> Query<M> {
    pub(in crate::data) async fn lock_many(
        &self,
        conn: &mut Conn,
        ids: &[M::Id],
    ) -> Result<Vec<M>> {
        let mut sorted = ids.to_vec();
        sorted.sort_unstable_by_key(|k| k.object_id());
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Error::Invalid("duplicate lock key"));
        }
        let mut result = Vec::with_capacity(sorted.len());
        for keys in sorted.chunks(GROUP_BINDS) {
            let mut query = self.clone();
            // Do not let caller-supplied display order dictate lock order.
            query.order.clear();
            query.filters.push(Filter::new(Expr::In(
                M::field("id")?,
                keys.iter().map(|k| k.scalar()).collect(),
            )));
            let mut sql = query.rows(conn.dialect(), &[], None, None)?;
            sql.push(conn.dialect().for_update());
            let rows = sql.fetch_all(&mut *conn).await?;
            if rows.len() != keys.len() {
                return Err(Error::NotFound);
            }
            for row in rows {
                result.push(M::decode(&Row(row))?)
            }
        }
        Ok(result)
    }

    pub(in crate::data) async fn set_many<T: Store>(
        &self,
        conn: &mut Conn,
        column: Column<M, T>,
        changes: Vec<(M::Id, T)>,
    ) -> Result<usize> {
        let field = registered::<M>(column.field())?;
        if M::FIELDS.iter().any(|f| f.kind == Kind::Revision) {
            return Err(Error::Invalid("batch changes require an unversioned model"));
        }
        let mut rows = Vec::with_capacity(changes.len());
        for (key, value) in changes {
            let assignment = column.set(value);
            validate(std::slice::from_ref(&assignment), false)?;
            rows.push((key, assignment.1));
        }
        rows.sort_unstable_by_key(|(k, _)| k.object_id());
        if rows.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(Error::Invalid("duplicate update key"));
        }
        let col = ident(field.column);
        for group in rows.chunks(GROUP_BINDS / 3) {
            let mut sql = db::query("UPDATE ");
            sql.push(ident(M::TABLE))
                .push(" AS q0 SET ")
                .push(&col)
                .push(" = CASE q0.id");
            for (key, value) in group {
                sql.push(" WHEN ");
                bind_key(&mut sql, key.object_id());
                sql.push(" THEN ");
                bind(&mut sql, field, value.literal()?)?;
            }
            sql.push(" ELSE q0.").push(&col).push(" END");
            self.write_predicates(&mut sql, conn.dialect())?;
            sql.push(" AND q0.id IN (");
            for (i, (key, _)) in group.iter().enumerate() {
                if i > 0 {
                    sql.push(",");
                }
                bind_key(&mut sql, key.object_id());
            }
            sql.push(")");
            // The MySQL connection requests FOUND_ROWS, so assigning an
            // unchanged value still counts as matching the scoped key.
            if sql.execute(&mut *conn).await?.rows_affected() != group.len() as u64 {
                return Err(Error::NotFound);
            }
        }
        Ok(rows.len())
    }
}

pub(in crate::data) async fn insert_many<M: Model>(
    conn: &mut Conn,
    rows: Vec<Vec<Assignment<M>>>,
    organization: Option<Scope>,
) -> Result<usize> {
    insert_with_target(conn, rows, organization, None).await
}

pub(in crate::data) async fn insert_with_target<M: Model>(
    conn: &mut Conn,
    mut rows: Vec<Vec<Assignment<M>>>,
    organization: Option<Scope>,
    conflict: Option<&Unique<M>>,
) -> Result<usize> {
    // Preserve which columns are absent, including per-row DB defaults.
    // Adjacent rows with the same column set can share an INSERT.
    for row in &mut rows {
        let _ = prepare_insert(row, organization)?;
        row.sort_unstable_by_key(|v| v.0.name);
    }
    let mut total = 0;
    let mut next = rows.into_iter().peekable();
    while let Some(row) = next.next() {
        if row.is_empty() {
            insert_scoped(conn, row, organization).await?;
            total += 1;
            continue;
        }
        let columns: Vec<_> = row.iter().map(|v| v.0).collect();
        let mut sql = db::query("INSERT INTO ");
        sql.push(ident(M::TABLE))
            .push(" (")
            .push(
                columns
                    .iter()
                    .map(|f| ident(f.column))
                    .collect::<Vec<_>>()
                    .join(","),
            )
            .push(") VALUES ");
        let write = |sql: &mut Sql, row: Vec<Assignment<M>>| -> Result<()> {
            sql.push("(");
            for (i, Assignment(field, value, _)) in row.into_iter().enumerate() {
                if i != 0 {
                    sql.push(",");
                }
                bind(sql, field, value.literal()?)?;
            }
            sql.push(")");
            Ok(())
        };
        write(&mut sql, row)?;
        let mut count = 1;
        while count < GROUP_BINDS / columns.len() {
            let Some(next_row) =
                next.next_if(|values| values.iter().map(|v| v.0).eq(columns.iter().copied()))
            else {
                break;
            };
            sql.push(",");
            write(&mut sql, next_row)?;
            count += 1;
        }
        if let Some(target) = conflict {
            target.write(&mut sql, &columns)?;
        }
        let written = sql.execute(&mut *conn).await?.rows_affected();
        if written > count as u64 || (written != count as u64 && conflict.is_none_or(|t| t.update))
        {
            return Err(Error::Storage);
        }
        total += written as usize;
    }
    Ok(total)
}
