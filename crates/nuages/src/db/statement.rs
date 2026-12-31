//! Templates and identifiers come from the framework. Values always travel
//! as bound SQLx arguments. No user-supplied SQL passes through this layer.
use super::{Conn, Pool, Row, Tx, connection::Phase, row::Read};
use crate::data::measurement::StatementStats;
use futures_util::TryStreamExt;
use std::{borrow::Cow, marker::PhantomData};
type Result<T> = std::result::Result<T, sqlx::Error>;

#[derive(serde::Serialize)]
pub(crate) enum Param {
    Integer(Option<i64>),
    Float(Option<f64>),
    Text(Option<String>),
    Bytes(Option<Vec<u8>>),
}
macro_rules! parameter {
    ($ty:ty,$variant:ident,$convert:expr) => {
        impl From<$ty> for Param {
            fn from(v: $ty) -> Self {
                Self::$variant(Some(($convert)(v)))
            }
        }
        impl From<Option<$ty>> for Param {
            fn from(v: Option<$ty>) -> Self {
                Self::$variant(v.map($convert))
            }
        }
    };
}
parameter!(f64, Float, std::convert::identity);
parameter!(i64, Integer, std::convert::identity);
parameter!(i32, Integer, i64::from);
parameter!(bool, Integer, i64::from);
parameter!(String, Text, std::convert::identity);
parameter!(&str, Text, str::to_owned);
parameter!(&String, Text, String::clone);
parameter!(Vec<u8>, Bytes, std::convert::identity);
parameter!(&[u8], Bytes, <[u8]>::to_vec);

pub(crate) trait SqlText {
    fn into_sql(self) -> Cow<'static, str>;
}
impl SqlText for &'static str {
    fn into_sql(self) -> Cow<'static, str> {
        Cow::Borrowed(self)
    }
}
impl SqlText for String {
    fn into_sql(self) -> Cow<'static, str> {
        Cow::Owned(self)
    }
}
impl SqlText for Cow<'_, str> {
    fn into_sql(self) -> Cow<'static, str> {
        Cow::Owned(self.into_owned())
    }
}
impl<T: SqlText> SqlText for sqlx::AssertSqlSafe<T> {
    fn into_sql(self) -> Cow<'static, str> {
        self.0.into_sql()
    }
}

pub(crate) struct Statement<T = Row> {
    text: Cow<'static, str>,
    values: Vec<Param>,
    output: PhantomData<fn() -> T>,
}

pub(crate) fn query(sql: impl SqlText) -> Statement {
    Statement::new(sql)
}
pub(crate) fn query_as<T>(sql: impl SqlText) -> Statement<T> {
    query(sql).scalar()
}
pub(crate) fn query_scalar<T>(sql: impl SqlText) -> Statement<T> {
    query(sql).scalar()
}

// Migration runners already own the transaction and the driver connection.
// Keep their execution on that connection without acquiring another lease.
pub(crate) enum Borrowed<'a> {
    #[cfg(feature = "sqlite")]
    Sqlite(&'a mut sqlx::SqliteConnection),
    #[cfg(feature = "postgres")]
    Postgres(&'a mut sqlx::PgConnection),
    #[cfg(feature = "mysql")]
    MySql(&'a mut sqlx::MySqlConnection),
}

impl Borrowed<'_> {
    pub(crate) fn dialect(&self) -> super::Dialect {
        match self {
            #[cfg(feature = "sqlite")]
            Self::Sqlite(_) => super::Dialect::Sqlite,
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => super::Dialect::Postgres,
            #[cfg(feature = "mysql")]
            Self::MySql(_) => super::Dialect::MySql,
        }
    }
}

pub(crate) enum Target<'a> {
    Connection(&'a mut Conn),
    Pool(&'a Pool),
    Borrowed(Borrowed<'a>),
}
impl<'a> From<&'a mut Borrowed<'_>> for Target<'a> {
    fn from(conn: &'a mut Borrowed<'_>) -> Self {
        Self::Borrowed(match conn {
            #[cfg(feature = "sqlite")]
            Borrowed::Sqlite(c) => Borrowed::Sqlite(c),
            #[cfg(feature = "postgres")]
            Borrowed::Postgres(c) => Borrowed::Postgres(c),
            #[cfg(feature = "mysql")]
            Borrowed::MySql(c) => Borrowed::MySql(c),
        })
    }
}
impl<'a> From<&'a Pool> for Target<'a> {
    fn from(p: &'a Pool) -> Self {
        Self::Pool(p)
    }
}
impl<'a> From<&'a mut Conn> for Target<'a> {
    fn from(c: &'a mut Conn) -> Self {
        Self::Connection(c)
    }
}
impl<'a> From<&'a mut Tx> for Target<'a> {
    fn from(t: &'a mut Tx) -> Self {
        Self::Connection(t)
    }
}

#[derive(Default)]
pub(crate) struct Outcome {
    changed: u64,
    inserted: Option<i64>,
}
impl Outcome {
    pub(crate) fn rows_affected(&self) -> u64 {
        self.changed
    }
    pub(crate) fn last_insert_id(&self) -> Option<i64> {
        self.inserted
    }
}

macro_rules! bound {
    ($text:expr, $values:expr) => {{
        let mut stmt = sqlx::query(sqlx::AssertSqlSafe($text));
        for value in $values {
            stmt = match value {
                Param::Integer(v) => stmt.bind(v),
                Param::Float(v) => stmt.bind(v),
                Param::Text(v) => stmt.bind(v),
                Param::Bytes(v) => stmt.bind(v),
            };
        }
        stmt
    }};
}

impl Statement {
    // Bind a cursor to SQL structure *and* arguments without publishing either.
    pub(crate) fn bound_digest(&self) -> crate::Result<[u8; 32]> {
        use sha2::{Digest, Sha256};
        Ok(Sha256::digest(serde_json::to_vec(&(&self.text, &self.values))?).into())
    }
    pub(crate) fn bind_count(&self) -> usize {
        self.values.len()
    }

    /// Only for framework-built direct reads. MySQL's ASCII-insensitive
    /// search emits letter pairs derived from the needle as quoted literals.
    /// Mask those as well as dropping all bound arguments. This is not a
    /// redactor for arbitrary SQL.
    pub(crate) fn preview_sql(self, dialect: super::Dialect) -> crate::Result<String> {
        let sql = match dialect {
            #[cfg(feature = "postgres")]
            super::Dialect::Postgres if !self.values.is_empty() => {
                numbered(&self.text, self.values.len())?.into_owned()
            }
            _ => self.text.into_owned(),
        };
        if !sql.contains('\'') {
            return Ok(sql);
        }
        let mut masked = String::with_capacity(sql.len());
        let mut parts = sql.split('\'');
        while let Some(text) = parts.next() {
            masked.push_str(text);
            if parts.next().is_some() {
                masked.push_str("'…'");
            }
        }
        Ok(masked)
    }

    pub(crate) fn new(sql: impl SqlText) -> Self {
        Self {
            text: sql.into_sql(),
            values: vec![],
            output: PhantomData,
        }
    }
    pub(crate) fn push(&mut self, sql: impl AsRef<str>) -> &mut Self {
        self.text.to_mut().push_str(sql.as_ref());
        self
    }
    pub(crate) fn push_bind(&mut self, value: impl Into<Param>) -> &mut Self {
        self.values.push(value.into());
        self.push("?")
    }
    pub(crate) fn scalar<T>(self) -> Statement<T> {
        Statement {
            text: self.text,
            values: self.values,
            output: PhantomData,
        }
    }
    pub(crate) async fn execute<'a>(self, dest: impl Into<Target<'a>>) -> Result<Outcome> {
        Ok(execute(self.text, self.values, dest.into(), Fetch::Execute)
            .await?
            .0)
    }

    // A materializing read consumes the entire result even if decoding a
    // model fails. An ordinary decoding error must leave the transaction
    // usable, and a later driver failure still takes precedence.
    pub(crate) async fn collect_rows<T: Send>(
        self,
        conn: &mut Conn,
        mut decode: impl FnMut(Row) -> crate::Result<T> + Send,
    ) -> crate::Result<Vec<T>> {
        let mut items = Ok(Vec::new());
        let mut append = |row| {
            if let Ok(values) = &mut items {
                match decode(row) {
                    Ok(item) => values.push(item),
                    Err(error) => items = Err(error),
                }
            }
        };
        execute(
            self.text,
            self.values,
            conn.into(),
            Fetch::Each(&mut append),
        )
        .await?;
        items
    }

    pub(crate) async fn stream<M, F: Future<Output = crate::Result<()>>>(
        self,
        conn: &mut Conn,
        decode: impl Fn(Row) -> crate::Result<M>,
        mut visit: impl FnMut(M) -> F,
    ) -> crate::Result<u64> {
        conn.ensure_active()?;
        let limit = conn.deadline()?.cloned();
        conn.run(Phase::Stream, async move |conn| {
            let Self { text, values, .. } = self;
            macro_rules! read {
                ($c:expr, $text:expr, $row:ident) => {{
                    let binds = values.len();
                    let stmt = bound!($text, values);
                    let stats = StatementStats::fetch(binds);
                    let mut rows = stmt.fetch($c.inner());
                    let mut count = 0_u64;
                    while let Some(row) = rows.try_next().await? {
                        stats.returned(1);
                        // A buffered driver can supply many ready rows before
                        // yielding. Keep cancellation responsive there too.
                        tokio::task::consume_budget().await;
                        if let Some(limit) = &limit {
                            limit.check()?;
                        }
                        visit(decode(Row::$row(row))?).await?;
                        count += 1;
                    }
                    Ok(count)
                }};
            }
            match conn {
                #[cfg(feature = "sqlite")]
                Conn::Sqlite(c) => read!(c, text.as_ref(), Sqlite),
                #[cfg(feature = "postgres")]
                Conn::Postgres(c) => {
                    let sql = numbered(&text, values.len())?;
                    read!(c, sql.as_ref(), Postgres)
                }
                #[cfg(feature = "mysql")]
                Conn::MySql(c) => read!(c, text.as_ref(), MySql),
                Conn::Interrupted(_, reason) => Err((*reason).into()),
            }
        })
        .await
    }
}
enum Fetch<'a> {
    All,
    Each(&'a mut (dyn FnMut(Row) + Send)),
    Optional,
    Execute,
}
impl<T: Read> Statement<T> {
    pub(crate) fn bind(mut self, value: impl Into<Param>) -> Self {
        self.values.push(value.into());
        self
    }
    pub(crate) async fn fetch_one<'a>(self, dest: impl Into<Target<'a>>) -> Result<T> {
        self.fetch_optional(dest)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }
    pub(crate) async fn fetch_optional<'a>(self, dest: impl Into<Target<'a>>) -> Result<Option<T>> {
        execute(self.text, self.values, dest.into(), Fetch::Optional)
            .await?
            .1
            .pop()
            .map(T::read)
            .transpose()
    }
    pub(crate) async fn fetch_all<'a>(self, dest: impl Into<Target<'a>>) -> Result<Vec<T>> {
        execute(self.text, self.values, dest.into(), Fetch::All)
            .await?
            .1
            .into_iter()
            .map(T::read)
            .collect()
    }
}

async fn execute(
    text: Cow<'static, str>,
    values: Vec<Param>,
    dest: Target<'_>,
    mode: Fetch<'_>,
) -> Result<(Outcome, Vec<Row>)> {
    let mut acquired;
    let conn = match dest {
        Target::Pool(p) => {
            acquired = p.acquire().await?;
            &mut acquired
        }
        Target::Connection(c) => c,
        Target::Borrowed(c) => return execute_on(c, text, values, mode).await,
    };
    conn.ensure_active()?;
    conn.run(Phase::Statement, async move |conn| {
        let raw = match conn {
            #[cfg(feature = "sqlite")]
            Conn::Sqlite(c) => Borrowed::Sqlite(c.inner()),
            #[cfg(feature = "postgres")]
            Conn::Postgres(c) => Borrowed::Postgres(c.inner()),
            #[cfg(feature = "mysql")]
            Conn::MySql(c) => Borrowed::MySql(c.inner()),
            Conn::Interrupted(_, reason) => return Err((*reason).into()),
        };
        let result = execute_on(raw, text, values, mode).await;
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        if let Err(error) = &result {
            conn.statement_failed(error).await;
        }
        result
    })
    .await
}

async fn execute_on(
    conn: Borrowed<'_>,
    text: Cow<'static, str>,
    values: Vec<Param>,
    mode: Fetch<'_>,
) -> Result<(Outcome, Vec<Row>)> {
    macro_rules! send {
        ($c:expr,$text:expr,$row:ident,|$r:ident|$id:expr) => {{
            let binds = values.len();
            let stmt = bound!($text, values);
            let stats = match &mode {
                Fetch::Execute => StatementStats::execute(binds),
                _ => StatementStats::fetch(binds),
            };
            let rows: Vec<Row> = match mode {
                Fetch::Execute => {
                    let $r = stmt.execute($c).await?;
                    stats.affected($r.rows_affected());
                    return Ok((
                        Outcome {
                            changed: $r.rows_affected(),
                            inserted: $id,
                        },
                        Vec::new(),
                    ));
                }
                Fetch::Optional => stmt
                    .fetch_optional($c)
                    .await?
                    .map(Row::$row)
                    .into_iter()
                    .collect(),
                Fetch::Each(append) => {
                    let mut cursor = stmt.fetch($c);
                    // SQLite copies values on its worker thread. Alternating
                    // collection and decoding in small batches avoids doing
                    // both per row while keeping raw storage independent of
                    // the result length. Server drivers can decode directly.
                    const SQLITE_BATCH: usize = 256;
                    let sqlite = matches!(super::Dialect::$row, super::Dialect::Sqlite);
                    let mut batch = Vec::new();
                    while let Some(row) = cursor.try_next().await? {
                        stats.returned(1);
                        if sqlite {
                            batch.push(row);
                            if batch.len() == SQLITE_BATCH {
                                for item in batch.drain(..) {
                                    append(Row::$row(item));
                                }
                            }
                        } else {
                            append(Row::$row(row));
                        }
                    }
                    for item in batch {
                        append(Row::$row(item));
                    }
                    return Ok((Outcome::default(), Vec::new()));
                }
                Fetch::All => stmt
                    .fetch_all($c)
                    .await?
                    .into_iter()
                    .map(Row::$row)
                    .collect(),
            };
            stats.returned(rows.len() as u64);
            Ok((Outcome::default(), rows))
        }};
    }
    match conn {
        #[cfg(feature = "sqlite")]
        Borrowed::Sqlite(c) => send!(c, text.as_ref(), Sqlite, |r| Some(r.last_insert_rowid())),
        #[cfg(feature = "postgres")]
        Borrowed::Postgres(c) => {
            let sql = numbered(&text, values.len())?;
            send!(c, sql.as_ref(), Postgres, |r| None)
        }
        #[cfg(feature = "mysql")]
        Borrowed::MySql(c) => send!(c, text.as_ref(), MySql, |r| i64::try_from(
            r.last_insert_id()
        )
        .ok()),
    }
}

// '?' is reserved for bindings in our internal templates. No bound values
// or arbitrary identifiers are interpolated in this conversion.
#[cfg(feature = "postgres")]
fn numbered(text: &str, count: usize) -> Result<Cow<'_, str>> {
    if count == 0 {
        return Ok(Cow::Borrowed(text));
    }
    let mut parts = text.split('?');
    let mut sql = String::with_capacity(text.len() + count * 2);
    sql.push_str(parts.next().unwrap_or_default());
    let mut n = 0;
    for part in parts {
        n += 1;
        sql.push('$');
        sql.push_str(&n.to_string());
        sql.push_str(part);
    }
    if n != count {
        return Err(sqlx::Error::Protocol("unexpected binding count".into()));
    }
    Ok(Cow::Owned(sql))
}

mod explain;
pub use explain::{PlanNode, QueryPlan};
