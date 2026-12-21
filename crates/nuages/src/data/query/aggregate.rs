//! Typed reductions. Values are aggregated at the source row's grain.
//! A group key and its metrics share the same scoped WHERE expression.
use super::{
    Column, Compare, Field, Kind, Marker, Model, Ordered, Query, Row, Scalar, Selection, Store,
    bind, db, ident, relations,
};
use crate::{Decimal, Error, Result, data::Transaction, db::Dialect};
use std::{collections::BTreeSet, marker::PhantomData, slice::Iter};

mod sealed {
    pub trait Measures {}
    pub trait Sum {}
}

/// A numeric column that has an exact, optional SQL sum.
pub trait Summable: sealed::Sum + Store {
    type Number: Store + Send;
    #[doc(hidden)]
    fn from_units(value: i64) -> Result<Self::Number>;
}
impl sealed::Sum for i64 {}
impl Summable for i64 {
    type Number = Self;
    fn from_units(value: i64) -> Result<Self> {
        Ok(value)
    }
}
impl<const P: u8, const S: u8> sealed::Sum for Decimal<P, S> {}
impl<const P: u8, const S: u8> Summable for Decimal<P, S> {
    type Number = Self;
    fn from_units(value: i64) -> Result<Self> {
        Self::from_scaled(value).map_err(|_| Error::Constraint)
    }
}
impl<T: Summable> sealed::Sum for Option<T> {}
impl<T: Summable> Summable for Option<T> {
    type Number = T::Number;
    fn from_units(value: i64) -> Result<Self::Number> {
        T::from_units(value)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Reduction {
    Count,
    Distinct,
    Sum,
    Min,
    Max,
}

#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct Term {
    field: &'static Field,
    check: fn(&'static Field) -> Result<()>,
    op: Reduction,
    alias: Option<&'static str>,
}
impl Term {
    pub(super) fn sql(&self, level: usize, dialect: Dialect, project: bool) -> Result<String> {
        (self.check)(self.field)?;
        if self.field.kind == Kind::Document && self.op != Reduction::Count {
            return Err(Error::Invalid("document aggregation"));
        }
        let field = format!("q{level}.{}", ident(self.field.column));
        Ok(match self.op {
            Reduction::Count => format!("COUNT({field})"),
            Reduction::Distinct => format!("COUNT(DISTINCT {field})"),
            Reduction::Min => format!("MIN({field})"),
            Reduction::Max => format!("MAX({field})"),
            Reduction::Sum if project => {
                // PostgreSQL SUM(bigint) and MySQL SUM(bigint) return wide
                // exact numerics. Do not cast them to a possibly clamped
                // integer or a binary float. Check the result in Rust.
                let ty = if dialect == Dialect::MySql {
                    "CHAR"
                } else {
                    "TEXT"
                };
                format!("CAST(SUM({field}) AS {ty})")
            }
            Reduction::Sum => format!("SUM({field})"),
        })
    }
    pub(super) fn name(&self, index: usize) -> Result<String> {
        match self.alias {
            None => Ok(format!("$metric{index}")),
            Some(name)
                if !name.is_empty()
                    && name.len() <= 63
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
            {
                Ok(name.to_owned())
            }
            _ => Err(Error::Invalid("aggregate alias")),
        }
    }
}

/// One typed output of an aggregate. Count is always present. Empty sums
/// and extrema (including all-NULL groups) return None.
pub struct Measure<M, T> {
    pub(super) term: Term,
    pub(super) read: fn(&Row, &str) -> Result<T>,
    model: Marker<M>,
}
impl<M, T> Copy for Measure<M, T> {}
impl<M, T> Clone for Measure<M, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M, T> Measure<M, T> {
    pub fn named(mut self, name: &'static str) -> Self {
        self.term.alias = Some(name);
        self
    }
}
impl<M: Model, T: Store + 'static> Column<M, T> {
    fn reduce<R>(self, op: Reduction, read: fn(&Row, &str) -> Result<R>) -> Measure<M, R> {
        Measure {
            term: Term {
                field: self.0,
                op,
                alias: None,
                check: |f| relations::selected(Column::<M, T>::__new(f)).map(drop),
            },
            read,
            model: PhantomData,
        }
    }
    /// Count non-null values. Use the primary key to count matching rows.
    pub fn count(self) -> Measure<M, i64> {
        self.reduce(Reduction::Count, i64::read)
    }
    pub fn count_distinct(self) -> Measure<M, i64> {
        self.reduce(Reduction::Distinct, i64::read)
    }
}
impl<M: Model, T: Summable + 'static> Column<M, T> {
    pub fn sum(self) -> Measure<M, Option<T::Number>> {
        self.reduce(Reduction::Sum, |row, alias| {
            let Some(raw) = row.0.try_get::<Option<String>>(alias)? else {
                return Ok(None);
            };
            let units = raw.parse::<i64>().map_err(|_| Error::Constraint)?;
            Ok(Some(T::from_units(units)?))
        })
    }
}
impl<M: Model, T: Ordered + 'static> Column<M, T> {
    pub fn min(self) -> Measure<M, Option<T::Bound>> {
        self.reduce(Reduction::Min, Option::<T::Bound>::read)
    }
    pub fn max(self) -> Measure<M, Option<T::Bound>> {
        self.reduce(Reduction::Max, Option::<T::Bound>::read)
    }
}

/// One HAVING condition. Repeated conditions are ANDed after grouping.
pub struct Having<M>(Term, Compare, Scalar, Marker<M>);
impl<M, T: Ordered> Measure<M, T> {
    pub fn compare(self, op: Compare, value: T::Bound) -> Having<M> {
        Having(self.term, op, value.scalar(), PhantomData)
    }
    pub fn gte(self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Gte, value)
    }
    pub fn gt(self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Gt, value)
    }
    pub fn lt(self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Lt, value)
    }
    pub fn lte(self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Lte, value)
    }
    pub fn eq(self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Eq, value)
    }
}

pub struct Grouped<'a, M, K> {
    query: &'a Query<M>,
    keys: K,
    having: Vec<Having<M>>,
}
impl<M: Model> Query<M> {
    pub fn group_by<K: Selection<M>>(&self, keys: K) -> Grouped<'_, M, K> {
        Grouped {
            query: self,
            keys,
            having: Vec::new(),
        }
    }
}
impl<M, K> Grouped<'_, M, K> {
    pub fn having(mut self, condition: Having<M>) -> Self {
        self.having.push(condition);
        self
    }
}

/// One measure or a tuple of measures. The result has the same structure.
pub trait Measures<M>: sealed::Measures + Copy + Send + Sync {
    type Output: Send;
    #[doc(hidden)]
    fn terms(self, out: &mut Vec<Term>);
    #[doc(hidden)]
    fn decode(self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output>;
}
impl<M, T> sealed::Measures for Measure<M, T> {}
impl<M, T: Send> Measures<M> for Measure<M, T> {
    type Output = T;
    fn terms(self, out: &mut Vec<Term>) {
        out.push(self.term)
    }
    fn decode(self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        (self.read)(row, aliases.next().ok_or(Error::Internal)?)
    }
}
macro_rules! metrics {
    ($($t:ident:$index:tt),+) => {
        impl<$($t:sealed::Measures),+> sealed::Measures for ($($t,)+) {}
        impl<M,$($t:Measures<M>),+> Measures<M> for ($($t,)+) {
            type Output=($($t::Output,)+);
            fn terms(self,out:&mut Vec<Term>){$(self.$index.terms(out);)+}
            fn decode(self,row:&Row,aliases:&mut Iter<'_,String>)->Result<Self::Output>{
                Ok(($(self.$index.decode(row,aliases)?,)+))
            }
        }
    }
}
metrics!(A:0);
metrics!(A:0,B:1);
metrics!(A:0,B:1,C:2);
metrics!(A:0,B:1,C:2,D:3);
metrics!(A:0,B:1,C:2,D:3,E:4);
metrics!(A:0,B:1,C:2,D:3,E:4,F:5);

fn outputs<M, A: Measures<M>>(measures: A, dialect: Dialect) -> Result<(String, Vec<String>)> {
    let mut terms = Vec::new();
    measures.terms(&mut terms);
    let mut aliases = Vec::new();
    let mut seen = BTreeSet::new();
    let mut outputs = Vec::new();
    for (i, term) in terms.iter().enumerate() {
        let alias = term.name(i)?;
        if !seen.insert(alias.to_ascii_lowercase()) {
            return Err(Error::Invalid("duplicate aggregate alias"));
        }
        outputs.push(format!(
            "{} AS {}",
            term.sql(0, dialect, true)?,
            ident(&alias)
        ));
        aliases.push(alias);
    }
    Ok((outputs.join(", "), aliases))
}

pub(super) fn aggregate_error(error: sqlx::Error) -> Error {
    // SQLite's integer SUM signals overflow instead of returning a float.
    #[cfg(feature = "sqlite")]
    if let sqlx::Error::Database(ref db) = error
        && db.try_downcast_ref::<sqlx::sqlite::SqliteError>().is_some()
        && db.message() == "integer overflow"
    {
        return Error::Constraint;
    }
    error.into()
}

impl Transaction {
    /// Reduce all matching rows in one statement, without a GROUP BY.
    pub async fn aggregate<M: Model, A: Measures<M>>(
        &mut self,
        query: &Query<M>,
        measures: A,
    ) -> Result<A::Output> {
        let query = self.prepare(query)?;
        let conn = self.connection_mut();
        let dialect = conn.dialect();
        let (fields, names) = outputs(measures, dialect)?;
        let mut sql = db::query(format!("SELECT {fields} FROM {} AS q0", ident(M::TABLE)));
        query.predicates(&mut sql, dialect)?;
        let row = Row(sql.fetch_one(conn).await.map_err(aggregate_error)?);
        measures.decode(&row, &mut names.iter())
    }

    /// Group by selected, authorized keys. The input's filters are applied
    /// before reduction. Groups are ordered by key with NULL last.
    pub async fn grouped<M: Model, K: Selection<M>, A: Measures<M>>(
        &mut self,
        group: Grouped<'_, M, K>,
        measures: A,
    ) -> Result<Vec<(K::Output, A::Output)>> {
        let query = self.prepare(group.query)?;
        let mut keys = Vec::new();
        group.keys.fields(&mut keys)?;
        if keys.iter().any(|f| f.kind == Kind::Document) {
            return Err(Error::Invalid("JSON document grouping"));
        }
        let selected = relations::select::<M, K>(group.keys, 0, "group")?;
        let conn = self.connection_mut();
        let dialect = conn.dialect();
        let (fields, names) = outputs(measures, dialect)?;
        let mut sql = db::query(format!(
            "SELECT {}, {fields} FROM {} AS q0",
            selected.sql,
            ident(M::TABLE)
        ));
        query.predicates(&mut sql, dialect)?;
        let columns = keys
            .iter()
            .map(|f| format!("q0.{}", ident(f.column)))
            .collect::<Vec<_>>();
        sql.push(" GROUP BY ").push(columns.join(", "));
        for (i, Having(term, op, value, _)) in group.having.iter().enumerate() {
            sql.push(if i == 0 { " HAVING " } else { " AND " })
                .push(term.sql(0, dialect, false)?)
                .push(op.sql());
            bind(&mut sql, term.field, value)?;
        }
        sql.push(" ORDER BY ");
        for (i, (field, col)) in keys.iter().zip(columns).enumerate() {
            if i > 0 {
                sql.push(", ");
            }
            if field.nullable {
                sql.push(format!("CASE WHEN {col} IS NULL THEN 1 ELSE 0 END, "));
            }
            sql.push(col);
        }
        sql.fetch_all(conn)
            .await
            .map_err(aggregate_error)?
            .into_iter()
            .map(|row| {
                let row = Row(row);
                Ok((
                    selected.read(&row)?,
                    measures.decode(&row, &mut names.iter())?,
                ))
            })
            .collect()
    }
}
