//! Keyset reads on an already authorized connection. A hidden candidate
//! can advance the internal scan, never the caller's continuation.
use super::super::{Conn, Joined, ReadColumns, SelectedRow, decode_join};
use super::{
    CursorKey, CursorPage, Dialect, Error, Field, Json, Mac, Model, Projection, QuerySet, Result,
    Row, Signer, Sort, Sql, decode, encode, order, scalar, signer, window,
};

pub(crate) struct ResourceCursor<'a, M> {
    query: &'a QuerySet<M>,
    fields: Vec<Sort>,
    key: &'a CursorKey,
    after: Option<&'a str>,
    size: u32,
    scope: (&'a str, Option<i64>),
}

impl<M: Model> QuerySet<M> {
    pub(crate) fn resource_cursor<'a>(
        &'a self,
        key: &'a CursorKey,
        after: Option<&'a str>,
        size: u32,
        scope: (&'a str, Option<i64>),
        check: impl Fn(&'static Field) -> Result<()>,
    ) -> Result<ResourceCursor<'a, M>> {
        let fields = order(self)?;
        // The implicit primary key travels in the token as well.
        for &(field, _) in &fields {
            check(field)?;
        }
        Ok(ResourceCursor {
            query: self,
            fields,
            key,
            after,
            size,
            scope,
        })
    }
}

impl<M: Model> ResourceCursor<'_, M> {
    fn signer(&self, sql: &Sql) -> Result<Signer> {
        let mut mac = signer(self.key, self.query, sql, &self.fields)?;
        mac.update(b"nuages/resource/v1");
        mac.update(&serde_json::to_vec(&self.scope)?);
        Ok(mac)
    }

    // The caller has checked both the selected columns and every key used
    // by the cursor, including keys absent from the returned Rust type.
    pub(crate) async fn typed<S: crate::data::Selection<M>>(
        &self,
        conn: &mut Conn,
        projection: Projection<'_, M, S>,
    ) -> Result<CursorPage<S::Output>> {
        let dialect = conn.dialect();
        let mut columns =
            projection.cursor_columns(self.query, dialect, self.fields.iter().map(|(f, _)| *f))?;
        let mac = self.signer(&columns.sql)?;
        let after = self
            .after
            .map(|token| decode(mac.clone(), &self.fields, token))
            .transpose()?;
        window(
            self.query,
            &self.fields,
            &mut columns.sql,
            dialect,
            after.as_deref(),
            self.size,
        )?;
        columns.read::<M, S>(conn, mac, self.size).await
    }

    pub(crate) async fn projected(
        &self,
        conn: &mut Conn,
        columns: &ReadColumns<M>,
    ) -> Result<CursorPage<SelectedRow<M>>> {
        let page = self
            .fetch(
                conn,
                |dialect| columns.cursor_selection(self.query, dialect),
                |row| columns.decode(row),
                |row, field| {
                    row.fields
                        .iter()
                        .find(|(f, _)| *f == field)
                        .map(|(_, value)| value.clone())
                        .ok_or(Error::Forbidden)
                },
                |_| Some(()),
            )
            .await?;
        Ok(page.map(|(row, ())| row))
    }

    pub(crate) async fn joined<A>(
        &self,
        conn: &mut Conn,
        joins: &[(&Field, &str)],
        admit: impl Fn(&M) -> Option<A>,
    ) -> Result<CursorPage<(Joined<M>, A)>> {
        self.fetch(
            conn,
            |dialect| {
                self.query
                    .row_selection(dialect, M::FIELDS.iter(), joins, None)
            },
            |row| decode_join::<M>(row, joins),
            |(row, _), field| Ok(row.value(field)),
            |(row, _)| admit(row),
        )
        .await
    }

    async fn fetch<T, A>(
        &self,
        conn: &mut Conn,
        select: impl Fn(Dialect) -> Result<Sql>,
        read: impl Fn(&Row) -> Result<T>,
        value: impl Fn(&T, &'static Field) -> Result<Json>,
        admit: impl Fn(&T) -> Option<A>,
    ) -> Result<CursorPage<(T, A)>> {
        let dialect = conn.dialect();
        let mut sql = select(dialect)?;
        let mac = self.signer(&sql)?;
        let mut after = self
            .after
            .map(|token| decode(mac.clone(), &self.fields, token))
            .transpose()?;
        let mut items: Vec<(T, A)> = Vec::new();
        loop {
            window(
                self.query,
                &self.fields,
                &mut sql,
                dialect,
                after.as_deref(),
                self.size,
            )?;
            let rows = sql.fetch_all(&mut *conn).await?;
            let full = rows.len() > self.size as usize;
            for (i, raw) in rows.into_iter().enumerate() {
                let row = read(&Row(raw))?;
                let grant = admit(&row);
                if grant.is_some() && items.len() == self.size as usize {
                    let (last, _) = items.last().ok_or(Error::Internal)?;
                    let tuple = self
                        .fields
                        .iter()
                        .map(|&(f, _)| value(last, f))
                        .collect::<Result<_>>()?;
                    return Ok(CursorPage {
                        items,
                        next: Some(encode(mac, tuple)?),
                    });
                }
                if i == self.size as usize {
                    // A Rust mask excluded at least one candidate. Advance
                    // strictly past this raw window without OFFSET or a
                    // second policy evaluation of an already visited row.
                    after = Some(
                        self.fields
                            .iter()
                            .map(|&(field, _)| scalar(field, value(&row, field)?))
                            .collect::<Result<_>>()?,
                    );
                }
                if let Some(grant) = grant {
                    items.push((row, grant));
                }
            }
            if !full {
                return Ok(CursorPage { items, next: None });
            }
            sql = select(dialect)?;
        }
    }
}
