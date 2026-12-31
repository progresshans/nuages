//! Typed positions into an annotation list. A position is created by the
//! selected expression, never parsed from a string submitted by a client.
use super::{
    super::{Compare, Kind, Order, Ordered, Scalar, SortDirection, bind_value, change, order_term},
    *,
};
use crate::data::OrderTerms;
use std::{
    ops::{BitAnd, BitOr, Not},
    sync::Arc,
};

/// A reference to a selected measure in a particular annotation layout.
/// Bare metrics sort descending; nullable values sort last by default.
pub struct Metric<M, D, T>(usize, Marker<(M, D, T)>);
impl<M, D, T> Copy for Metric<M, D, T> {}
impl<M, D, T> Clone for Metric<M, D, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M, D, T> Metric<M, D, T> {
    pub(super) fn new(slot: usize) -> Self {
        Self(slot, PhantomData)
    }
}

impl<M, D, T: Ordered> Metric<M, D, T> {
    pub fn compare(self, op: Compare, value: T::Bound) -> MetricFilter<D> {
        MetricFilter(
            Arc::new(Test::Compare(self.0, op, T::KIND, value.scalar())),
            PhantomData,
        )
    }
    pub fn eq(self, value: T::Bound) -> MetricFilter<D> {
        self.compare(Compare::Eq, value)
    }
    pub fn ne(self, value: T::Bound) -> MetricFilter<D> {
        self.compare(Compare::Ne, value)
    }
    pub fn gt(self, value: T::Bound) -> MetricFilter<D> {
        self.compare(Compare::Gt, value)
    }
    pub fn gte(self, value: T::Bound) -> MetricFilter<D> {
        self.compare(Compare::Gte, value)
    }
    pub fn lt(self, value: T::Bound) -> MetricFilter<D> {
        self.compare(Compare::Lt, value)
    }
    pub fn lte(self, value: T::Bound) -> MetricFilter<D> {
        self.compare(Compare::Lte, value)
    }

    fn sort(self, direction: SortDirection) -> MetricOrder<M, D> {
        MetricOrder(Sort::Metric(self.0, direction, T::NULLABLE), PhantomData)
    }
    pub fn asc(self) -> MetricOrder<M, D> {
        self.sort(SortDirection::ASC)
    }
    pub fn desc(self) -> MetricOrder<M, D> {
        self.sort(SortDirection::DESC)
    }
}

impl<M, D, T> Metric<M, D, Option<T>> {
    pub fn is_null(self) -> MetricFilter<D> {
        MetricFilter(Arc::new(Test::Null(self.0)), PhantomData)
    }
    pub fn is_not_null(self) -> MetricFilter<D> {
        !self.is_null()
    }
}

enum Test {
    Compare(usize, Compare, Kind, Scalar),
    Null(usize),
    And(Arc<Test>, Arc<Test>),
    Or(Arc<Test>, Arc<Test>),
    Not(Arc<Test>),
}

/// Predicates on independent per-parent measures, applied before paging.
pub struct MetricFilter<D>(Arc<Test>, Marker<D>);
impl<D> BitAnd for MetricFilter<D> {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self(Arc::new(Test::And(self.0, rhs.0)), PhantomData)
    }
}
impl<D> BitOr for MetricFilter<D> {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(Arc::new(Test::Or(self.0, rhs.0)), PhantomData)
    }
}
impl<D> Not for MetricFilter<D> {
    type Output = Self;
    fn not(self) -> Self {
        Self(Arc::new(Test::Not(self.0)), PhantomData)
    }
}

fn column(aliases: &[String], position: usize) -> Result<String> {
    let alias = aliases
        .get(position)
        .ok_or(Error::Invalid("unknown annotation"))?;
    Ok(format!("q0.{}", ident(alias)))
}

impl Test {
    fn require(&self, keys: &mut BTreeSet<usize>) {
        match self {
            Self::Compare(key, ..) | Self::Null(key) => {
                keys.insert(*key);
            }
            Self::And(left, right) | Self::Or(left, right) => {
                left.require(keys);
                right.require(keys);
            }
            Self::Not(inner) => inner.require(keys),
        }
    }
    fn write(&self, sql: &mut Sql, aliases: &[String]) -> Result<()> {
        sql.push("(");
        match self {
            Self::Compare(key, op, kind, value) => {
                sql.push(column(aliases, *key)?).push(op.sql());
                bind_value(sql, *kind, "annotation", value)?;
            }
            Self::Null(key) => {
                sql.push(column(aliases, *key)?).push(" IS NULL");
            }
            Self::And(left, right) | Self::Or(left, right) => {
                left.write(sql, aliases)?;
                sql.push(if matches!(self, Self::And(..)) {
                    " AND "
                } else {
                    " OR "
                });
                right.write(sql, aliases)?;
            }
            Self::Not(inner) => {
                sql.push("NOT ");
                inner.write(sql, aliases)?;
            }
        }
        sql.push(")");
        Ok(())
    }
}

/// Either a measure or a local parent column in a metric ordering.
pub struct MetricOrder<M, D>(Sort<M>, Marker<D>);
enum Sort<M> {
    Metric(usize, SortDirection, bool),
    Column(Order<M>),
}

impl<M, D> From<Order<M>> for MetricOrder<M, D> {
    fn from(value: Order<M>) -> Self {
        Self(Sort::Column(value), PhantomData)
    }
}
impl<M, D> MetricOrder<M, D> {
    #[must_use]
    pub fn nulls_first(mut self) -> Self {
        match &mut self.0 {
            Sort::Metric(_, direction, _) => direction.nulls_first = true,
            Sort::Column(key) => *key = key.nulls_first(),
        }
        self
    }
    #[must_use]
    pub fn nulls_last(mut self) -> Self {
        match &mut self.0 {
            Sort::Metric(_, direction, _) => direction.nulls_first = false,
            Sort::Column(key) => *key = key.nulls_last(),
        }
        self
    }
}

pub(super) struct Controls<M> {
    tests: Vec<Arc<Test>>,
    order: Arc<[Sort<M>]>,
}

impl<M> Default for Controls<M> {
    fn default() -> Self {
        Self {
            tests: Vec::new(),
            order: Arc::default(),
        }
    }
}

impl<M> Clone for Controls<M> {
    fn clone(&self) -> Self {
        Self {
            tests: self.tests.clone(),
            order: self.order.clone(),
        }
    }
}

impl<M: Model> Controls<M> {
    pub(super) fn filter<D>(&mut self, condition: MetricFilter<D>) {
        self.tests.push(condition.0);
    }

    pub(super) fn order<D>(&mut self, terms: impl OrderTerms<MetricOrder<M, D>>) {
        let mut order = Vec::new();
        terms.append_to(&mut order);
        self.order = order.into_iter().map(|term| term.0).collect();
    }

    pub(super) fn clear_order(&mut self) {
        self.order = Arc::default();
    }

    pub(super) fn empty(&self) -> bool {
        self.tests.is_empty() && self.order.is_empty()
    }

    /// Keyed and cardinality reads skip ORDER BY, but an illegal ordering
    /// must still fail. The model key only breaks final page ties.
    fn required(&self, ordered: bool) -> Result<BTreeSet<usize>> {
        let mut keys = BTreeSet::new();
        for test in &self.tests {
            test.require(&mut keys);
        }
        for sort in &*self.order {
            match sort {
                Sort::Metric(key, ..) => {
                    if ordered {
                        keys.insert(*key);
                    }
                }
                Sort::Column(order) => {
                    let field = order.local_field()?;
                    change::readable::<M>(field)?;
                    super::super::check_sortable(field)?;
                }
            }
        }
        Ok(keys)
    }

    fn apply(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        aliases: &[String],
        parent: &QuerySet<M>,
        ordered: bool,
    ) -> Result<()> {
        for (i, test) in self.tests.iter().enumerate() {
            sql.push(if i == 0 { " WHERE " } else { " AND " });
            test.write(sql, aliases)?;
        }
        if !ordered {
            return Ok(());
        }
        if self.order.is_empty() {
            return parent.order(sql, dialect);
        }
        sql.push(" ORDER BY ");
        for sort in &*self.order {
            match sort {
                Sort::Metric(key, direction, nullable) => {
                    direction.column(sql, dialect, &column(aliases, *key)?, *nullable)?
                }
                Sort::Column(order) => {
                    let field = order.local_field()?;
                    order_term(sql, dialect, 0, field, order.direction(), field.nullable)?;
                    if field.kind.is_key() {
                        return Ok(());
                    }
                }
            }
            sql.push(", ");
        }
        QuerySet::<M>::implicit_order(sql, 0);
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Purpose {
    Rows(ProjectionSpan),
    // The caller supplies positions. Apply all parent and metric filters
    // but do not calculate a sort-only alias or sort the results again.
    Keys,
    Count,
    Exists,
}

impl AnnotationPlan {
    /// Keep a single declaration per reduction, even when the projection,
    /// WHERE and ORDER BY all use it. A CTE gives every engine the same SQL
    /// alias scope. It does not force the optimizer to materialize a result.
    pub(super) fn measured<M: Model, A: Annotations<M>>(
        tx: &mut Transaction,
        parent: &QuerySet<M>,
        annotations: &A,
        controls: &Controls<M>,
        project: bool,
        purpose: Purpose,
    ) -> Result<Self> {
        let window = match purpose {
            Purpose::Rows(span) => Some(span),
            _ => None,
        };
        let rows = window.is_some() || matches!(purpose, Purpose::Keys);
        if rows && project && controls.empty() {
            return Self::compile(tx, parent, annotations, None, window);
        }
        let parent = tx.prepare(parent)?;
        let dialect = tx.connection_mut().dialect();
        let required = controls.required(window.is_some())?;
        let mut sql = db::query(r#"WITH "$measures" AS (SELECT "#);
        if rows {
            sql.push(
                M::FIELDS
                    .iter()
                    .map(|f| format!("q0.{}", ident(f.column)))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        } else {
            sql.push("q0.id");
        }
        let (aliases, cast_sum) = {
            let mut list = AnnotationList {
                transaction: tx,
                sql: &mut sql,
                dialect,
                aliases: vec![],
                cast_sum: vec![],
                required: (!(rows && project)).then_some(&required),
                derived: true,
                names: M::FIELDS
                    .iter()
                    .map(|f| f.column.to_ascii_lowercase())
                    .collect(),
            };
            annotations.append(&mut list)?;
            (list.aliases, list.cast_sum)
        };
        parent.row_source(&mut sql, dialect, &[], None)?;
        sql.push(") SELECT ");
        match purpose {
            Purpose::Rows(_) | Purpose::Keys => {
                sql.push(
                    M::FIELDS
                        .iter()
                        .map(|f| f.projected(dialect, "q0."))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                if project {
                    for (i, alias) in aliases.iter().enumerate() {
                        let name = column(&aliases, i)?;
                        sql.push(", ");
                        if cast_sum[i] {
                            sql.push("CAST(")
                                .push(name)
                                .push(if dialect == Dialect::MySql {
                                    " AS CHAR)"
                                } else {
                                    " AS TEXT)"
                                });
                        } else {
                            sql.push(name);
                        }
                        sql.push(" AS ").push(ident(alias));
                    }
                }
            }
            Purpose::Count => {
                sql.push("COUNT(*)");
            }
            Purpose::Exists => {
                sql.push("1");
            }
        }
        sql.push(r#" FROM "$measures" AS q0"#);
        controls.apply(&mut sql, dialect, &aliases, &parent, window.is_some())?;
        match purpose {
            Purpose::Rows(span) => Self::span(&mut sql, dialect, span)?,
            Purpose::Keys | Purpose::Count => {}
            Purpose::Exists => {
                sql.push(" LIMIT 1");
            }
        }
        check_binds(&sql, dialect)?;
        Ok(Self { sql, aliases })
    }
}
