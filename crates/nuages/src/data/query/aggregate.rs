//! Typed reductions. Values are aggregated at the source row's grain.
//! A group key and its metrics share the same scoped WHERE expression.
use super::{
    Column, Field, Filter, Kind, Marker, Model, Node, Ordered, QuerySet, Row, Sql, SqlFunction,
    Store, ValueExpr,
    change::{read_result, readable},
    db, ident, predicate, relations,
};
use crate::{Decimal, Error, Result, data::Transaction, db::Dialect};
use std::{collections::BTreeSet, marker::PhantomData, slice::Iter};

mod average;
mod group;
pub use average::Average;
pub use group::{Grouped, Groups, Having, MeasureOrder};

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
macro_rules! integer_sum {
    ($($number:ty),+) => {$(
        impl sealed::Sum for $number {}
        impl Summable for $number {
            type Number = i64;
            fn from_units(value:i64) -> Result<i64> { Ok(value) }
        }
    )+}
}
integer_sum!(i16, u16, i32, u32, i64);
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
    Function(SqlFunction),
    Count,
    Sum,
    Average,
    Min,
    Max,
}

#[derive(Clone, Copy)]
pub(super) struct Spec {
    op: Reduction,
    distinct: bool,
    alias: Option<&'static str>,
}

#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct AggregateColumn {
    field: &'static Field,
    check: fn(&'static Field) -> Result<()>,
}

#[derive(Clone)]
enum Source {
    Column(AggregateColumn),
    Expression(Node, Kind),
}

impl Source {
    fn kind(&self) -> Kind {
        match self {
            Self::Column(column) => column.field.kind,
            Self::Expression(_, kind) => *kind,
        }
    }
}

/// Plain column metrics remain Copy. Computed metrics and conditions own
/// their input so callers may build them from temporary expressions.
#[doc(hidden)]
pub struct AggregateInput<M> {
    source: Source,
    filter: Option<Filter<M>>,
}
impl<M> From<AggregateColumn> for AggregateInput<M> {
    fn from(column: AggregateColumn) -> Self {
        Self {
            source: Source::Column(column),
            filter: None,
        }
    }
}
impl<M> Clone for AggregateInput<M> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            filter: self.filter.clone(),
        }
    }
}

#[doc(hidden)]
pub struct Term<M> {
    pub(super) input: AggregateInput<M>,
    pub(super) spec: Spec,
}

impl Spec {
    pub(super) fn wide_sum(self) -> bool {
        self.op == Reduction::Sum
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

impl<M: Model> Term<M> {
    // The source and every predicate matter. A hidden column used only
    // in CASE or a metric's filter can change an otherwise visible count.
    fn visit_local(&self, visit: &mut dyn FnMut(&'static Field) -> Result<()>) -> Result<()> {
        match &self.input.source {
            Source::Column(c) => visit(c.field)?,
            Source::Expression(node, _) => node.visit_local(visit)?,
        }
        if let Some(condition) = &self.input.filter {
            condition.0.visit_local(visit)?;
        }
        Ok(())
    }

    // A computed grouping key adds one inner SELECT. Carry only columns
    // required by the outer reductions, including filters and CASE arms.
    fn columns(&self, columns: &mut BTreeSet<&'static str>) -> Result<()> {
        let mut collect = |f: &'static Field| {
            readable::<M>(f)?;
            columns.insert(f.column);
            Ok(())
        };
        self.visit_local(&mut collect)?;
        // The scalar overflow branch may reference the row key to keep
        // constant folding from evaluating an unselected failure branch.
        if matches!(self.input.source, Source::Expression(..)) || self.input.filter.is_some() {
            columns.insert("id");
        }
        Ok(())
    }

    fn reduction(
        &self,
        sql: &mut Sql,
        level: usize,
        dialect: Dialect,
        op: Reduction,
    ) -> Result<()> {
        let input = &self.input;
        if input.source.kind() == Kind::Document && (op != Reduction::Count || self.spec.distinct) {
            return Err(Error::Invalid("document aggregation"));
        }
        sql.push(match op {
            Reduction::Function(function) => function.identifier(dialect)?,
            Reduction::Count => "COUNT",
            Reduction::Sum => "SUM",
            Reduction::Min => "MIN",
            Reduction::Max => "MAX",
            Reduction::Average => return Err(Error::Internal),
        })
        .push("(");
        if self.spec.distinct
            && matches!(
                op,
                Reduction::Count | Reduction::Sum | Reduction::Function(_)
            )
        {
            sql.push("DISTINCT ");
        }
        if let Some(condition) = &input.filter {
            // A conditional projection can expose a hidden value through a
            // count. Apply the same local read boundary as a CASE expression.
            condition.0.visit_local(&mut readable::<M>)?;
            sql.push("CASE WHEN ");
            predicate(sql, dialect, None, &condition.0, level)?;
            sql.push(" THEN ");
        }
        match &input.source {
            Source::Column(column) => {
                (column.check)(column.field)?;
                sql.push(column.field.expression(dialect, level));
            }
            Source::Expression(node, kind) => node.render_read::<M>(sql, dialect, level, *kind)?,
        }
        if input.filter.is_some() {
            sql.push(" END");
        }
        sql.push(")");
        Ok(())
    }

    pub(super) fn value(&self, sql: &mut Sql, level: usize, dialect: Dialect) -> Result<()> {
        self.reduction(sql, level, dialect, self.spec.op)
    }

    pub(super) fn project(&self, sql: &mut Sql, level: usize, dialect: Dialect) -> Result<()> {
        self.project_with(sql, level, dialect, |_| Ok(()))
    }

    pub(super) fn project_window(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        over: impl Fn(&mut Sql) -> Result<()>,
    ) -> Result<()> {
        if self.spec.distinct {
            return Err(Error::Invalid("DISTINCT window aggregate"));
        }
        self.project_with(sql, 0, dialect, over)
    }

    // An OVER clause belongs to each reduction before wire casts. In an
    // average the SUM and COUNT must see the exact same frame and predicate.
    fn project_with(
        &self,
        sql: &mut Sql,
        level: usize,
        dialect: Dialect,
        over: impl Fn(&mut Sql) -> Result<()>,
    ) -> Result<()> {
        if !matches!(self.spec.op, Reduction::Sum | Reduction::Average) {
            self.value(sql, level, dialect)?;
            return over(sql);
        }
        // Cast only at the wire boundary. HAVING and ordering must retain
        // the native numeric result even when a wide SUM is out of i64.
        let average = self.spec.op == Reduction::Average;
        let mysql = dialect == Dialect::MySql;
        if average && mysql {
            sql.push("CONCAT(");
        }
        sql.push("CAST(");
        self.reduction(sql, level, dialect, Reduction::Sum)?;
        over(sql)?;
        sql.push(if mysql { " AS CHAR)" } else { " AS TEXT)" });
        if average {
            // Both parts use exactly the same NULL, DISTINCT and filter
            // rules. NULL SUM propagates through both forms of concatenation.
            sql.push(if mysql { ", '/', " } else { " || '/' || " });
            self.reduction(sql, level, dialect, Reduction::Count)?;
            over(sql)?;
            if mysql {
                sql.push(")");
            }
        }
        Ok(())
    }
}

/// One typed reduction. Count is always present. Empty sums, averages
/// and extrema (including all-NULL groups) return None.
pub struct Measure<M, T, I = AggregateColumn> {
    pub(super) input: I,
    pub(super) spec: Spec,
    pub(super) read: fn(&Row, &str) -> Result<T>,
    model: Marker<M>,
}
impl<M, T, I: Copy> Copy for Measure<M, T, I> {}
impl<M, T, I: Clone> Clone for Measure<M, T, I> {
    fn clone(&self) -> Self {
        Self {
            input: self.input.clone(),
            spec: self.spec,
            read: self.read,
            model: PhantomData,
        }
    }
}

impl<M, T, I> Measure<M, T, I> {
    pub fn named(mut self, name: &'static str) -> Self {
        self.spec.alias = Some(name);
        self
    }

    /// Reduce each non-NULL value once. Does not deduplicate source rows.
    pub fn distinct(mut self) -> Self {
        self.spec.distinct = true;
        self
    }

    /// Narrow this metric only. Repeated conditions are combined with AND.
    pub fn filter(self, condition: Filter<M>) -> Measure<M, T, AggregateInput<M>>
    where
        I: Into<AggregateInput<M>>,
    {
        let mut input = self.input.into();
        input.filter = Some(match input.filter {
            Some(previous) => previous.and(condition),
            None => condition,
        });
        Measure {
            input,
            spec: self.spec,
            read: self.read,
            model: PhantomData,
        }
    }

    pub(super) fn term(&self) -> Term<M>
    where
        I: Clone + Into<AggregateInput<M>>,
    {
        Term {
            input: self.input.clone().into(),
            spec: self.spec,
        }
    }
}

impl<M: Model, T: Store + 'static> Column<M, T> {
    fn reduce<R>(self, op: Reduction, read: fn(&Row, &str) -> Result<R>) -> Measure<M, R> {
        Measure {
            input: AggregateColumn {
                field: self.0,
                check: |f| relations::selected(Column::<M, T>::__new(f)).map(drop),
            },
            spec: Spec {
                op,
                alias: None,
                distinct: false,
            },
            read,
            model: PhantomData,
        }
    }
}

impl<M: Model, T: Store + 'static> ValueExpr<M, T> {
    fn reduce<R>(
        self,
        op: Reduction,
        read: fn(&Row, &str) -> Result<R>,
    ) -> Measure<M, R, AggregateInput<M>> {
        Measure {
            input: AggregateInput {
                source: Source::Expression(self.node, T::KIND),
                filter: None,
            },
            spec: Spec {
                op,
                alias: self.alias,
                distinct: false,
            },
            read,
            model: PhantomData,
        }
    }
}

/// A reduction over a computed value, including an application-declared
/// aggregate. This is the same measure type used by group and window queries.
pub type ComputedMeasure<M, T> = Measure<M, T, AggregateInput<M>>;

impl SqlFunction {
    #[doc(hidden)]
    pub fn aggregate<M: Model, T: Store + 'static, R: Store>(
        self,
        input: impl Into<ValueExpr<M, T>>,
    ) -> ComputedMeasure<M, R> {
        input
            .into()
            .reduce(Reduction::Function(self), read_result::<R>)
    }
}

// Column and expression reductions share the same type bounds and decoders.
macro_rules! reductions {
    ($value:ident, $input:ty) => {
        impl<M: Model, T: Store + 'static> $value<M, T> {
            /// Count non-null values. Use the primary key to count matching rows.
            pub fn count(self) -> Measure<M, i64, $input> {
                self.reduce(Reduction::Count, i64::read)
            }
            pub fn count_distinct(self) -> Measure<M, i64, $input> {
                self.count().distinct()
            }
        }

        impl<M: Model, T: Summable + 'static> $value<M, T> {
            pub fn sum(self) -> Measure<M, Option<T::Number>, $input> {
                self.reduce(Reduction::Sum, |row, alias| {
                    let Some(raw) = row.0.try_get::<Option<String>>(alias)? else {
                        return Ok(None);
                    };
                    let units = raw.parse::<i64>().map_err(|_| Error::Constraint)?;
                    Ok(Some(T::from_units(units)?))
                })
            }
            /// Exact arithmetic mean, with explicit rounding at the point of use.
            pub fn avg(self) -> Measure<M, Option<Average>, $input> {
                self.reduce(Reduction::Average, |row, alias| {
                    Average::read(row, alias, T::KIND)
                })
            }
        }
        impl<M: Model, T: Ordered + 'static> $value<M, T> {
            pub fn min(self) -> Measure<M, Option<T::Bound>, $input> {
                self.reduce(Reduction::Min, Option::<T::Bound>::read)
            }
            pub fn max(self) -> Measure<M, Option<T::Bound>, $input> {
                self.reduce(Reduction::Max, Option::<T::Bound>::read)
            }
        }
    };
}
reductions!(Column, AggregateColumn);
reductions!(ValueExpr, AggregateInput<M>);

/// One measure or a tuple of measures. The result has the same structure.
pub trait Measures<M>: sealed::Measures + Send + Sync {
    type Output: Send;
    #[doc(hidden)]
    fn terms(&self, out: &mut Vec<Term<M>>);
    #[doc(hidden)]
    fn decode(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output>;
}
impl<M, T, I> sealed::Measures for Measure<M, T, I> {}
impl<M, T: Send, I: Clone + Into<AggregateInput<M>> + Send + Sync> Measures<M>
    for Measure<M, T, I>
{
    type Output = T;
    fn terms(&self, out: &mut Vec<Term<M>>) {
        out.push(self.term())
    }
    fn decode(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        (self.read)(row, aliases.next().ok_or(Error::Internal)?)
    }
}
macro_rules! metrics {
    ($($t:ident:$index:tt),+) => {
        impl<$($t:sealed::Measures),+> sealed::Measures for ($($t,)+) {}
        impl<M,$($t:Measures<M>),+> Measures<M> for ($($t,)+) {
            type Output=($($t::Output,)+);
            fn terms(&self,out:&mut Vec<Term<M>>){$(self.$index.terms(out);)+}
            fn decode(&self,row:&Row,aliases:&mut Iter<'_,String>)->Result<Self::Output>{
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

fn outputs<M: Model>(
    sql: &mut Sql,
    terms: &[Term<M>],
    dialect: Dialect,
    reserved: impl Iterator<Item = String>,
) -> Result<Vec<String>> {
    let mut aliases = Vec::new();
    let mut seen = reserved.collect::<BTreeSet<_>>();
    for (i, term) in terms.iter().enumerate() {
        let alias = term.spec.name(i)?;
        if !seen.insert(alias.to_ascii_lowercase()) {
            return Err(Error::Invalid("duplicate aggregate alias"));
        }
        if i > 0 {
            sql.push(", ");
        }
        term.project(sql, 0, dialect)?;
        sql.push(" AS ").push(ident(&alias));
        aliases.push(alias);
    }
    Ok(aliases)
}

pub(super) fn check_binds(sql: &Sql, dialect: Dialect) -> Result<()> {
    if sql.bind_count() > relations::bind_limit(dialect) {
        return Err(Error::Invalid("query parameter limit"));
    }
    Ok(())
}

// Resource reports check these exact terms against the caller's field mask
// before handing them to the same compiler used by storage-only queries.
pub(crate) struct BoundMeasures<'a, M, A> {
    measures: &'a A,
    terms: Vec<Term<M>>,
}

impl<'a, M: Model, A: Measures<M>> BoundMeasures<'a, M, A> {
    pub(crate) fn new(measures: &'a A) -> Self {
        let mut terms = Vec::new();
        measures.terms(&mut terms);
        Self { measures, terms }
    }

    pub(crate) fn visit_fields(
        &self,
        mut visit: impl FnMut(&'static Field) -> Result<()>,
    ) -> Result<()> {
        for term in &self.terms {
            term.visit_local(&mut visit)?;
        }
        Ok(())
    }
}

impl Transaction {
    /// Reduce all matching rows in one statement, without a GROUP BY.
    pub async fn aggregate<M: Model, A: Measures<M>>(
        &mut self,
        query: &QuerySet<M>,
        measures: A,
    ) -> Result<A::Output> {
        let query = self.prepare(query)?;
        query
            .reduce(self.connection_mut(), BoundMeasures::new(&measures))
            .await
    }
}

impl<M: Model> QuerySet<M> {
    pub(crate) async fn reduce<A: Measures<M>>(
        &self,
        conn: &mut db::Conn,
        bound: BoundMeasures<'_, M, A>,
    ) -> Result<A::Output> {
        let dialect = conn.dialect();
        let mut sql = db::query("SELECT ");
        let names = outputs(&mut sql, &bound.terms, dialect, std::iter::empty())?;
        sql.push(format!(" FROM {} AS q0", ident(M::TABLE)));
        self.predicates(&mut sql, dialect)?;
        check_binds(&sql, dialect)?;
        let row = Row(sql.fetch_one(conn).await?);
        bound.measures.decode(&row, &mut names.iter())
    }
}
