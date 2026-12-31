//! Forward-only keyset pagination. A cursor captures the last sort tuple,
//! not the whole result set or a connection. Every call reapplies the query.
use super::{
    Dialect, Field, Json, Kind, Model, Projected, Projection, QuerySet, Row, Scalar, SortDirection,
    Sql, bind, decode_window, ident, registered, relations::bind_limit, scalar,
};
use crate::{
    Error, Result,
    data::{ColumnReader, QueryPlan, SqlPreview, Transaction},
};
use hmac::{Hmac, KeyInit, Mac};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};

mod resource;

/// An application-managed secret for authenticating pagination positions.
/// Share it across replicas and keep it separate from other credentials.
/// Tokens reveal the public sort values. They do not authorize a read.
pub struct CursorKey([u8; 32]);

impl CursorKey {
    pub fn new(key: [u8; 32]) -> Self {
        Self(key)
    }
    /// Useful for local apps. A restart invalidates tokens from this key.
    pub fn generate() -> Result<Self> {
        let mut bytes = [0; 32];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| Error::Unavailable)?;
        Ok(Self(bytes))
    }
}

/// One forward page. A missing position means the selection is exhausted.
#[derive(serde::Serialize)]
pub struct CursorPage<M> {
    pub items: Vec<M>,
    pub next: Option<String>,
}

impl<T> CursorPage<T> {
    /// Map projected rows while retaining the original continuation.
    #[must_use]
    pub fn map<U>(self, f: impl FnMut(T) -> U) -> CursorPage<U> {
        CursorPage {
            items: self.items.into_iter().map(f).collect(),
            next: self.next,
        }
    }
}

type Signer = Hmac<Sha256>;
const INVALID: Error = Error::Invalid("cursor");
type Sort = (&'static Field, SortDirection);

fn order<M: Model>(query: &QuerySet<M>) -> Result<Vec<Sort>> {
    let terms = query.row_order();
    if terms.iter().any(|term| term.is_related()) {
        return Err(Error::Invalid("cursor ordering requires local columns"));
    }
    let mut fields = Vec::new();
    for sort in terms {
        let field = registered::<M>(sort.field())?;
        fields.push((field, sort.direction()));
        if field.kind.is_key() {
            break;
        }
    }
    if fields.last().is_none_or(|(f, _)| !f.kind.is_key()) {
        fields.push((M::field("id")?, SortDirection::ASC));
    }
    if fields.iter().any(|(f, _)| {
        !M::COLUMNS.contains(&f.column) || matches!(f.kind, Kind::Document | Kind::Pg(_))
    }) {
        return Err(Error::Invalid("cursor requires visible, ordered columns"));
    }
    Ok(fields)
}

fn signer<M: Model>(
    key: &CursorKey,
    query: &QuerySet<M>,
    sql: &Sql,
    fields: &[Sort],
) -> Result<Signer> {
    let mut mac = Signer::new_from_slice(&key.0).map_err(|_| Error::Internal)?;
    mac.update(b"nuages/page/v1");
    mac.update(&sql.bound_digest()?);
    let organization = query
        .source
        .organization
        .map(|scope| (scope.table, scope.key));
    // Keep the v1 tuple for existing NULL-last cursors. Bind the placement
    // for each NULL-first term alongside its field and direction.
    #[derive(serde::Serialize)]
    struct SortKey(
        &'static str,
        Kind,
        bool,
        bool,
        #[serde(skip_serializing_if = "Option::is_none")] Option<&'static str>,
    );
    let sort = fields
        .iter()
        .map(|(f, d)| {
            SortKey(
                f.column,
                f.kind,
                f.nullable,
                d.descending,
                d.nulls_first.then_some("first"),
            )
        })
        .collect::<Vec<_>>();
    mac.update(&Sha256::digest(serde_json::to_vec(&(
        M::NAME,
        M::TABLE,
        organization,
        sort,
    ))?));
    Ok(mac)
}

fn encode(mut mac: Signer, values: Vec<Json>) -> Result<String> {
    let data = serde_json::to_vec(&values)?;
    mac.update(&data);
    Ok(format!(
        "{}.{}",
        hex::encode(mac.finalize().into_bytes()),
        hex::encode(data)
    ))
}
fn decode(mut mac: Signer, fields: &[Sort], token: &str) -> Result<Vec<Scalar>> {
    let (tag, body) = token.split_once('.').ok_or(INVALID)?;
    let mut signature = [0; 32];
    hex::decode_to_slice(tag, &mut signature).map_err(|_| INVALID)?;
    let bytes = hex::decode(body).map_err(|_| INVALID)?;
    mac.update(&bytes);
    mac.verify_slice(&signature).map_err(|_| INVALID)?;
    let values: Vec<Json> = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if fields.len() != values.len() {
        return Err(INVALID);
    }
    fields
        .iter()
        .zip(values)
        .map(|((f, _), v)| scalar(f, v).map_err(|_| INVALID))
        .collect()
}

// Lexicographic comparison, using a linear number of bind parameters.
// Each term's NULL placement is independent of ascending/descending direction.
fn seek(sql: &mut Sql, dialect: Dialect, fields: &[Sort], values: &[Scalar]) -> Result<()> {
    let mut close = 0;
    for (i, ((field, direction), value)) in fields.iter().zip(values).enumerate() {
        let column = format!("q0.{}", ident(field.column));
        sql.push("(");
        close += 1;
        if i == 0 && fields.len() > 1 && !field.nullable {
            // Let the index start at the leading boundary even when the
            // remaining keys have different directions. For a required
            // ascending key, x > a OR (x = a AND tail) is equivalent to
            // x >= a AND (x <> a OR tail), using the same two bindings.
            sql.push(&column)
                .push(if direction.descending { " <= " } else { " >= " });
            bind(sql, dialect, field, value)?;
            sql.push(" AND (").push(column).push(" <> ");
            bind(sql, dialect, field, value)?;
            sql.push(" OR ");
            close += 1;
        } else if matches!(value, Scalar::Null) {
            // From a NULL-first position, every non-NULL value follows.
            // Equal NULLs use the remaining terms, ending with a non-NULL key.
            if direction.nulls_first {
                sql.push(&column).push(" IS NOT NULL OR ");
            }
            sql.push(column).push(" IS NULL AND ");
        } else {
            if field.nullable && !direction.nulls_first {
                sql.push(&column).push(" IS NULL OR ");
            }
            sql.push(&column)
                .push(if direction.descending { " < " } else { " > " });
            bind(sql, dialect, field, value)?;
            if i + 1 < fields.len() {
                sql.push(" OR ").push(column).push(" = ");
                bind(sql, dialect, field, value)?;
                sql.push(" AND ");
            }
        }
    }
    sql.push(")".repeat(close));
    Ok(())
}

fn position<M: Model>(
    query: &QuerySet<M>,
    fields: &[Sort],
    sql: &mut Sql,
    dialect: Dialect,
    key: &CursorKey,
    after: Option<&str>,
    size: u32,
) -> Result<Signer> {
    let mac = signer(key, query, sql, fields)?;
    let values = after
        .map(|token| decode(mac.clone(), fields, token))
        .transpose()?;
    window(query, fields, sql, dialect, values.as_deref(), size)?;
    Ok(mac)
}

fn window<M: Model>(
    query: &QuerySet<M>,
    fields: &[Sort],
    sql: &mut Sql,
    dialect: Dialect,
    values: Option<&[Scalar]>,
    size: u32,
) -> Result<()> {
    if let Some(values) = values {
        sql.push(" AND ");
        seek(sql, dialect, fields, values)?;
    }
    query.order(sql, dialect)?;
    sql.push(" LIMIT ").push_bind(i64::from(size) + 1);
    if sql.bind_count() > bind_limit(dialect) {
        return Err(Error::Invalid("query parameter limit"));
    }
    Ok(())
}

impl Transaction {
    fn cursor_statement<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<(Sql, Signer, Vec<Sort>)> {
        if size == 0 {
            return Err(Error::Invalid("page"));
        }
        let query = self.prepare(query)?;
        let fields = order(&query)?;
        let conn = self.connection_mut();
        let dialect = conn.dialect();
        // A read-only mapping can intentionally omit large or unsupported
        // columns from an external table. Use the normal model selection.
        let mut sql = query.row_selection(dialect, M::FIELDS.iter(), &[], None)?;
        let mac = position(&query, &fields, &mut sql, dialect, key, after, size)?;
        Ok((sql, mac, fields))
    }

    /// Explain a [Self::cursor_page] read, validating the same cursor and scope.
    pub async fn explain_cursor<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<QueryPlan> {
        let (sql, _, _) = self.cursor_statement(query, key, after, size)?;
        sql.explain(self.connection_mut()).await
    }

    /// Read a page after an authenticated position. The ordering is extended
    /// with the primary key if necessary. A cursor can outlive its last row.
    pub async fn cursor_page<M: Model>(
        &mut self,
        query: &QuerySet<M>,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<CursorPage<M>> {
        let (sql, mac, fields) = self.cursor_statement(query, key, after, size)?;
        let conn = self.connection_mut();
        let (items, has_next) = decode_window(sql.fetch_all(conn).await?, size, M::decode)?;
        let next = if has_next {
            let row = items.last().ok_or(Error::Internal)?;
            Some(encode(
                mac,
                fields.iter().map(|(f, _)| row.value(f)).collect(),
            )?)
        } else {
            None
        };
        Ok(CursorPage { items, next })
    }
}

pub(super) struct CursorColumns {
    pub(super) sql: Sql,
    pub(super) names: Vec<String>,
    pub(super) readers: Vec<(ColumnReader, String)>,
}

impl<M: Model, S: Projected<M>> Projection<'_, M, S> {
    fn cursor_plan(
        &self,
        tx: &mut Transaction,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<(CursorColumns, Signer)> {
        if size == 0 {
            return Err(Error::Invalid("page"));
        }
        let query = tx.prepare(self.query)?;
        let fields = order(&query)?;
        let dialect = tx.connection_mut().dialect();
        let mut columns = self.cursor_columns(&query, dialect, fields.iter().map(|(f, _)| *f))?;
        let mac = position(&query, &fields, &mut columns.sql, dialect, key, after, size)?;
        Ok((columns, mac))
    }

    /// Inspect the projection and necessary cursor keys, without reading rows.
    pub fn preview_cursor(
        &self,
        tx: &mut Transaction,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<SqlPreview> {
        let (columns, _) = self.cursor_plan(tx, key, after, size)?;
        Ok(SqlPreview {
            bind_count: columns.sql.bind_count(),
            sql: columns.sql.preview_sql(tx.connection_mut().dialect())?,
        })
    }

    /// Explain the projected cursor read including its necessary sort keys.
    pub async fn explain_cursor(
        &self,
        tx: &mut Transaction,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<QueryPlan> {
        let (columns, _) = self.cursor_plan(tx, key, after, size)?;
        columns.sql.explain(tx.connection_mut()).await
    }

    /// Page over the base query's order. Only the projection and required
    /// visible sort keys are read. The token is bound to this selection.
    pub async fn cursor_page(
        &self,
        tx: &mut Transaction,
        key: &CursorKey,
        after: Option<&str>,
        size: u32,
    ) -> Result<CursorPage<S::Output>> {
        let (columns, mac) = self.cursor_plan(tx, key, after, size)?;
        columns.read::<M, S>(tx.connection_mut(), mac, size).await
    }
}

impl CursorColumns {
    async fn read<M: Model, S: Projected<M>>(
        self,
        conn: &mut crate::db::Conn,
        mac: Signer,
        size: u32,
    ) -> Result<CursorPage<S::Output>> {
        let rows = self.sql.fetch_all(conn).await?;
        let more = rows.len() > size as usize;
        let mut items = Vec::with_capacity(rows.len().min(size as usize));
        let mut next = None;
        for raw in rows.into_iter().take(size as usize) {
            let row = Row(raw);
            items.push(S::decode(&row, &mut self.names.iter())?);
            if more && items.len() == size as usize {
                let values = self
                    .readers
                    .iter()
                    .map(|(read, name)| read(&row, name))
                    .collect::<Result<_>>()?;
                next = Some(encode(mac, values)?);
                break;
            }
        }
        Ok(CursorPage { items, next })
    }
}
