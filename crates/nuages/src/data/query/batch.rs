//! Bounded SQL statements, not a business limit on cart or batch size.
//! Work stays on a single application transaction. 900 parameters per
//! values group leaves room below even SQLite's historical 999 default
//! for the scope and common filters. The driver's own limit still applies
//! to independently supplied expressions.
use super::*;

mod mutation;

pub(in crate::data) const GROUP_BINDS: usize = 900;

impl<M: Model> QuerySet<M> {
    // Read only the requested fields plus the key used to restore positions.
    // Each repeated position gets a fresh decode of the same borrowed row.
    // Neither models nor the fields of a projection need to implement Clone.
    pub(crate) async fn get_many_on<V: Send>(
        &self,
        conn: &mut Conn,
        ids: &[M::Id],
        fields: impl Iterator<Item = &'static Field> + Clone + Send,
        decode: impl Fn(&Row) -> Result<V> + Sync,
    ) -> Result<Vec<Option<V>>> {
        let dialect = conn.dialect();
        let width = self.key_capacity(dialect, 0)?;
        let key = M::field("id")?;
        let column = Column::<M, M::Id>::__new(key);
        let extra = (!fields.clone().any(|field| field == key)).then_some(key);
        let (keys, mut results) = crate::data::keyed_rows(ids);
        for batch in keys.chunks(width) {
            let query = self.refine(column.is_in(batch.iter().copied()));
            let sql = query.row_selection(dialect, fields.clone().chain(extra), &[], None)?;
            sql.collect_rows(conn, |raw| {
                let row = Row(raw);
                let id = M::Id::read(&row, key.column)?;
                results.insert(id, decode(&row)?, |_| decode(&row))
            })
            .await?;
        }
        Ok(results.items)
    }

    // The action supplies its own accumulator. A confirmation can fold
    // rows into a digest without retaining the result set. Execution keeps
    // the authorized raw rows for typed reads on the same connection.
    pub(crate) async fn visit_action_rows(
        &self,
        conn: &mut Conn,
        keys: Option<&[M::Id]>,
        lock: bool,
        identity_only: bool,
        mut visit: impl FnMut(Row) -> Result<()> + Send,
    ) -> Result<()> {
        let dialect = conn.dialect();
        let key = Column::<M, M::Id>::__new(M::field("id")?);
        let ordered = self.clone().order_by_expr(key.asc());
        let width = ordered.key_capacity(dialect, 0)?;
        let mut chunks = keys.map(|keys| keys.chunks(width));
        loop {
            let query;
            let selected = if let Some(chunks) = &mut chunks {
                let Some(group) = chunks.next() else { break };
                query = ordered.refine(key.is_in(group.iter().copied()));
                &query
            } else {
                &ordered
            };
            let fields = M::FIELDS
                .iter()
                .filter(|f| !identity_only || f.kind.is_key() || f.kind == Kind::Revision);
            let mut sql = selected.select_rows(dialect, fields, &[], None, None)?;
            if lock {
                sql.push(dialect.for_update());
            }
            // Drain the current statement on a policy/decoding error.
            // The driver can then return its connection to the pool just
            // as it would after an ordinary materialized read.
            let mut result = Ok(());
            sql.stream(
                conn,
                |raw| Ok(Row(raw)),
                |row| {
                    if result.is_ok() {
                        result = visit(row);
                    }
                    std::future::ready(Ok(()))
                },
            )
            .await?;
            result?;
            if chunks.is_none() {
                break;
            }
        }
        Ok(())
    }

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
            query.source.order = vec![Order::new(M::field("id")?, false)?];
            query.source.filters.push(Filter::new(Expr::In(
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

    pub(in crate::data) async fn set_many_on<T: Store>(
        &self,
        conn: &mut Conn,
        column: Column<M, T>,
        changes: Vec<(M::Id, T)>,
    ) -> Result<usize> {
        registered::<M>(column.field())?;
        if M::FIELDS.iter().any(|f| f.kind == Kind::Revision) {
            return Err(Error::Invalid("batch changes require an unversioned model"));
        }
        let rows = changes
            .into_iter()
            .map(|(id, value)| (id, None, [column.set(value)]))
            .collect();
        self.update_many(conn, rows).await
    }
}

pub(in crate::data) async fn insert_many<M: Model>(
    conn: &mut Conn,
    rows: Vec<Vec<Assignment<M>>>,
    organization: Option<Scope>,
) -> Result<usize> {
    insert_with_target(
        conn,
        rows,
        organization,
        None,
        clock::WriteTime::creation::<M>()?,
    )
    .await
}

pub(in crate::data) async fn insert_with_target<M: Model>(
    conn: &mut Conn,
    mut rows: Vec<Vec<Assignment<M>>>,
    organization: Option<Scope>,
    conflict: Option<&Unique<M>>,
    clock: clock::WriteTime,
) -> Result<usize> {
    // Preserve which columns are absent, including per-row DB defaults.
    // Adjacent rows with the same column set can share an INSERT.
    // A supplied value and an omitted factory can produce the same set
    // of INSERT columns but different ON CONFLICT UPDATE columns.
    let track = conflict.is_some_and(|c| c.update) && M::FIELDS.iter().any(|f| f.factory);
    let mut omitted = Vec::new();
    for row in &mut rows {
        if track {
            let missing: Vec<_> = M::FIELDS
                .iter()
                .filter(|f| f.factory && !row.iter().any(|a| a.field().name == f.name))
                .map(|f| f.name)
                .collect();
            omitted.push(missing);
        }
        let _ = prepare_insert(row, organization, clock)?;
        row.sort_unstable_by_key(|v| v.0.name);
    }
    let mut total = 0;
    let mut next = rows.into_iter().enumerate().peekable();
    while let Some((index, row)) = next.next() {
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
                bind(sql, conn.dialect(), field, value.literal()?)?;
            }
            sql.push(")");
            Ok(())
        };
        write(&mut sql, row)?;
        let mut count = 1;
        while count < GROUP_BINDS / columns.len() {
            let Some((_, next_row)) = next.next_if(|(j, values)| {
                (!track || omitted[*j] == omitted[index])
                    && values.iter().map(|v| v.0).eq(columns.iter().copied())
            }) else {
                break;
            };
            sql.push(",");
            write(&mut sql, next_row)?;
            count += 1;
        }
        if let Some(target) = conflict {
            let mut updates = columns;
            if track {
                updates.retain(|f| !omitted[index].contains(&f.name));
            }
            target.write(&mut sql, &updates)?;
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
