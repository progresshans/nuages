//! PostgreSQL omits comments from its column expression and index
//! placement from pg_get_indexdef. Compare the values requested by the
//! installed prefix, in one round trip independent of the annotation count.
use super::{Error, PgConnection, Plan, Result};

pub(super) async fn verify(conn: &mut PgConnection, plan: &Plan, applied: usize) -> Result<()> {
    let Some(batch) = applied
        .checked_sub(1)
        .and_then(|position| plan.batches.get(position))
    else {
        return Ok(());
    };
    if batch.annotations.is_empty() {
        return Ok(());
    }
    let mut tables = Vec::new();
    let mut fields = Vec::new();
    let mut indexes = Vec::new();
    for item in &batch.annotations {
        tables.push(item.table.as_str());
        fields.push(item.column.as_str());
        indexes.push(item.index.as_ref().map_or("", |(name, _)| name.as_str()));
    }
    let values: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT pg_catalog.col_description(t.oid, a.attnum), s.spcname::text
         FROM unnest($1::text[], $2::text[], $3::text[]) WITH ORDINALITY AS m(tbl,col,idx,pos)
         JOIN pg_catalog.pg_namespace n ON n.nspname = current_schema()
         JOIN pg_catalog.pg_class t ON t.relnamespace = n.oid AND t.relname::text = m.tbl
         JOIN pg_catalog.pg_attribute a ON a.attrelid = t.oid AND a.attname::text = m.col
             AND a.attnum > 0 AND NOT a.attisdropped
         JOIN pg_catalog.pg_database d ON d.datname = current_database()
         LEFT JOIN pg_catalog.pg_class i ON i.relnamespace = n.oid AND i.relname::text = m.idx
         LEFT JOIN pg_catalog.pg_index x ON x.indexrelid = i.oid AND x.indrelid = t.oid
             AND x.indnkeyatts = 1 AND x.indkey[0] = a.attnum
         LEFT JOIN pg_catalog.pg_tablespace s ON x.indexrelid IS NOT NULL
             AND s.oid = CASE WHEN i.reltablespace = 0 THEN d.dattablespace ELSE i.reltablespace END
         ORDER BY m.pos",
    )
    .bind(tables)
    .bind(fields)
    .bind(indexes)
    .fetch_all(conn)
    .await?;
    if values.len() != batch.annotations.len() {
        return Err(Error::Schema(
            "missing PostgreSQL column with a managed annotation".into(),
        ));
    }
    for (item, (comment, space)) in batch.annotations.iter().zip(values) {
        if item.comment.is_some() && item.comment != comment {
            return Err(Error::Schema(format!(
                "{}.{}: PostgreSQL column comment differs from migration history",
                item.table, item.column
            )));
        }
        if let Some((index, expected)) = &item.index
            && space.as_ref() != Some(expected)
        {
            return Err(Error::Schema(format!(
                "{}.{index}: PostgreSQL index tablespace differs from migration history",
                item.table
            )));
        }
    }
    Ok(())
}
