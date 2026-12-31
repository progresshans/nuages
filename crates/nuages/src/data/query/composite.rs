//! Natural-key records share field codecs, predicates, parameter binding
//! and transaction ownership with ordinary models. Their primary key stays
//! a typed tuple throughout. There is no implicit object ID.
use super::{
    Assignment, Dialect, Error, Field, Filter, Result, Row, Scalar, Sql, bind, db, ident,
    predicate, relations::batch_width, validate_literal,
};
use crate::{
    data::{CheckExpr, TextRule, Transaction, current::access, keyed_rows},
    db::TxMode,
};
use std::any::TypeId;

mod write;

/// A bare storage model declared with `#[model(primary_key(...))]`.
/// Register it with `App::composite`. The order of the tuple is the
/// declared primary-key order. Mutations never replace key fields.
pub trait CompositeModel: Send + Sync + Sized + 'static {
    type PrimaryKey: Send + 'static;
    type Columns: Sync + 'static;
    const NAME: &'static str;
    const TABLE: &'static str;
    const FIELDS: &'static [Field];
    const PRIMARY: &'static [&'static str];
    const UNIQUE: &'static [&'static [&'static str]];
    const INDEXES: &'static [&'static [&'static str]];
    fn cols() -> &'static Self::Columns;
    fn pk(&self) -> Self::PrimaryKey;
    #[doc(hidden)]
    fn parts(key: Self::PrimaryKey) -> Vec<Scalar>;
    #[doc(hidden)]
    fn decode(row: &Row) -> Result<Self>;
    #[doc(hidden)]
    fn text_rule(field: &str) -> Option<TextRule>;
    #[doc(hidden)]
    fn validator(field: &str) -> Option<crate::data::FieldValidator>;
    #[doc(hidden)]
    fn insert_default(_field: &str) -> Option<Result<Scalar>> {
        None
    }
    #[doc(hidden)]
    fn checks() -> Vec<CheckExpr> {
        Vec::new()
    }

    fn query() -> CompositeQuery<Self> {
        CompositeQuery(Filter::all())
    }

    fn filter<F: Into<Filter<Self>>>(
        select: impl FnOnce(&Self::Columns) -> F,
    ) -> CompositeQuery<Self> {
        Self::query().filter(select)
    }

    fn get<K: CompositeKeys<Self>>(keys: K) -> impl Future<Output = Result<K::Output>> + Send {
        async move { Self::query().get(keys).await }
    }

    fn all() -> impl Future<Output = Result<Vec<Self>>> + Send {
        async { Self::query().all().await }
    }

    fn count() -> impl Future<Output = Result<i64>> + Send {
        async { Self::query().count().await }
    }

    fn create(
        values: impl Into<Vec<Assignment<Self>>>,
    ) -> impl Future<Output = Result<Self>> + Send {
        write::save(None, values.into())
    }

    fn update(
        key: Self::PrimaryKey,
        values: impl Into<Vec<Assignment<Self>>>,
    ) -> impl Future<Output = Result<Self>> + Send {
        write::save(Some(Self::parts(key)), values.into())
    }

    fn delete(key: Self::PrimaryKey) -> impl Future<Output = Result<()>> + Send {
        write::delete::<Self>(Self::parts(key))
    }
}

/// Tuple inputs yield a record. Collections of tuples preserve missing
/// positions and repetitions, just as the single-column lookup does.
#[doc(hidden)]
pub trait CompositeKeys<M: CompositeModel>: Send {
    type Output: Send;
    fn keys(self) -> Vec<M::PrimaryKey>;
    fn finish(rows: Vec<Option<M>>) -> Result<Self::Output>;
}

macro_rules! owned {
    ($ty:ty $(, $size:ident)?) => {
        impl<M: CompositeModel $(, const $size: usize)?> CompositeKeys<M> for $ty {
            type Output = Vec<Option<M>>;
            fn keys(self) -> Vec<M::PrimaryKey> { self.into() }
            fn finish(rows: Self::Output) -> Result<Self::Output> { Ok(rows) }
        }
    };
}
owned!(Vec<M::PrimaryKey>);
owned!([M::PrimaryKey; N], N);

impl<M: CompositeModel, T: AsRef<[M::PrimaryKey]> + Sync + ?Sized> CompositeKeys<M> for &T
where
    M::PrimaryKey: Clone,
{
    type Output = Vec<Option<M>>;
    fn keys(self) -> Vec<M::PrimaryKey> {
        self.as_ref().to_vec()
    }
    fn finish(rows: Self::Output) -> Result<Self::Output> {
        Ok(rows)
    }
}

/// An ordered selection over a registered natural-key model.
pub struct CompositeQuery<M>(Filter<M>);

fn authorize<M: CompositeModel>(tx: &mut Transaction) -> Result<()> {
    tx.check_ready()?;
    if !tx.storage.direct.contains(&TypeId::of::<M>()) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

fn primary<M: CompositeModel>() -> Result<Vec<&'static Field>> {
    M::PRIMARY
        .iter()
        .map(|&name| {
            M::FIELDS
                .iter()
                .find(|f| f.name == name)
                .ok_or(Error::Invalid("composite key field"))
        })
        .collect()
}

fn registered<M: CompositeModel>(field: &Field) -> Result<()> {
    if M::FIELDS.contains(field) {
        Ok(())
    } else {
        Err(Error::Invalid("field"))
    }
}

fn bind_row<M: CompositeModel>(
    sql: &mut Sql,
    dialect: Dialect,
    fields: &[&Field],
    parts: &[Scalar],
) -> Result<()> {
    if fields.len() != parts.len() {
        return Err(Error::Invalid("composite key width"));
    }
    sql.push("(");
    for (i, (&field, value)) in fields.iter().zip(parts).enumerate() {
        if i > 0 {
            sql.push(", ");
        }
        validate_literal(field, value, M::text_rule(field.name), None)?;
        bind(sql, dialect, field, value)?;
    }
    sql.push(")");
    Ok(())
}

fn columns(fields: &[&Field]) -> String {
    fields
        .iter()
        .map(|f| ident(f.column))
        .collect::<Vec<_>>()
        .join(", ")
}

impl<M: CompositeModel> CompositeQuery<M> {
    pub fn filter<F: Into<Filter<M>>>(self, select: impl FnOnce(&M::Columns) -> F) -> Self {
        Self(self.0.and(select(M::cols()).into()))
    }

    fn select(&self, dialect: Dialect, count: bool) -> Result<Sql> {
        let mut sql = db::query("SELECT ");
        if count {
            sql.push("COUNT(*)");
        } else {
            sql.push(
                M::FIELDS
                    .iter()
                    .map(|f| f.projected(dialect, "q0."))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        sql.push(" FROM ")
            .push(ident(M::TABLE))
            .push(" AS q0 WHERE ");
        self.0.0.visit_local(&mut |field| registered::<M>(field))?;
        predicate(&mut sql, dialect, None, &self.0.0, 0)?;
        Ok(sql)
    }

    pub async fn all(&self) -> Result<Vec<M>> {
        access(TxMode::Snapshot, async |tx| self.all_in(tx).await).await
    }

    /// Read in an existing caller-owned transaction, including a checked
    /// external table mapping.
    pub async fn all_in(&self, tx: &mut Transaction) -> Result<Vec<M>> {
        authorize::<M>(tx)?;
        let db = tx.connection_mut();
        let mut sql = self.select(db.dialect(), false)?;
        sql.push(" ORDER BY ").push(columns(&primary::<M>()?));
        sql.collect_rows(db, |row| M::decode(&Row(row))).await
    }

    pub async fn count(&self) -> Result<i64> {
        access(TxMode::Snapshot, async |tx| {
            authorize::<M>(tx)?;
            let db = tx.connection_mut();
            Ok(self
                .select(db.dialect(), true)?
                .scalar::<i64>()
                .fetch_one(db)
                .await?)
        })
        .await
    }

    pub async fn get<K: CompositeKeys<M>>(&self, keys: K) -> Result<K::Output> {
        access(TxMode::Snapshot, async move |tx| {
            self.get_in(tx, keys).await
        })
        .await
    }

    pub async fn get_in<K: CompositeKeys<M>>(
        &self,
        tx: &mut Transaction,
        keys: K,
    ) -> Result<K::Output> {
        authorize::<M>(tx)?;
        let parts = keys.keys().into_iter().map(M::parts).collect::<Vec<_>>();
        K::finish(self.lookup(tx.connection_mut(), &parts).await?)
    }

    async fn lookup(&self, db: &mut db::Conn, ids: &[Vec<Scalar>]) -> Result<Vec<Option<M>>> {
        let dialect = db.dialect();
        let primary = primary::<M>()?;
        let mut sql = self.select(dialect, false)?;
        let width = batch_width(dialect, sql.bind_count())? / primary.len();
        if width == 0 {
            return Err(Error::Invalid("composite key parameter limit"));
        }
        let (keys, mut rows) = keyed_rows(ids);
        let mut batches = keys.chunks(width).peekable();
        while let Some(batch) = batches.next() {
            sql.push(" AND (").push(columns(&primary)).push(") IN (");
            for (i, parts) in batch.iter().enumerate() {
                if i > 0 {
                    sql.push(", ");
                }
                bind_row::<M>(&mut sql, dialect, &primary, parts)?;
            }
            sql.push(")");
            sql.collect_rows(db, |raw| {
                let row = Row(raw);
                let model = M::decode(&row)?;
                rows.insert(M::parts(model.pk()), model, |_| M::decode(&row))
            })
            .await?;
            if batches.peek().is_none() {
                break;
            }
            sql = self.select(dialect, false)?;
        }
        Ok(rows.items)
    }
}
