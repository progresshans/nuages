//! Keep group selection and ranking in SQL. Ranking is computed after
//! HAVING; neither an input order nor a client-side sort can truncate a group.
use super::super::{
    Column, Compare, Dialect, Model, Order, Ordered, Page, Projected, ProjectionOrder, QuerySet,
    Row, Scalar, SortDirection, Sql, Store, bind_value, db, decode_page, ident, paging, relations,
    relations::GroupKey,
};
use super::{
    AggregateColumn, AggregateInput, BoundMeasures, Measure, Measures, Reduction, Term,
    check_binds, outputs,
};
use crate::{
    Error, Result,
    data::{HasColumns, QueryPlan, SqlPreview, Transaction},
};

use std::collections::BTreeSet;

/// Conditions on reduced groups. SQL three-valued logic applies to NULLs.
pub struct Having<M>(Condition<M>);
enum Condition<M> {
    Test(Term<M>, Compare, Scalar),
    Null(Term<M>, bool),
    And(Box<Having<M>>, Box<Having<M>>),
    Or(Box<Having<M>>, Box<Having<M>>),
    Not(Box<Having<M>>),
}
impl<M> Having<M> {
    pub fn and(self, other: Self) -> Self {
        Self(Condition::And(Box::new(self), Box::new(other)))
    }
    pub fn or(self, other: Self) -> Self {
        Self(Condition::Or(Box::new(self), Box::new(other)))
    }
}
impl<M> std::ops::Not for Having<M> {
    type Output = Self;
    fn not(self) -> Self {
        Self(Condition::Not(Box::new(self)))
    }
}
impl<M: Model> Having<M> {
    fn visit_terms(&self, visit: &mut impl FnMut(&Term<M>) -> Result<()>) -> Result<()> {
        match &self.0 {
            Condition::Test(term, ..) | Condition::Null(term, ..) => visit(term),
            Condition::And(left, right) | Condition::Or(left, right) => {
                left.visit_terms(visit)?;
                right.visit_terms(visit)
            }
            Condition::Not(inner) => inner.visit_terms(visit),
        }
    }

    fn write(&self, sql: &mut Sql, dialect: Dialect) -> Result<()> {
        sql.push("(");
        match &self.0 {
            Condition::Test(term, comparison, value) => {
                term.value(sql, 0, dialect)?;
                sql.push(comparison.sql());
                bind_value(sql, term.input.source.kind(), "aggregate", value)?;
            }
            Condition::Null(term, is_null) => {
                term.value(sql, 0, dialect)?;
                sql.push(if *is_null { " IS NULL" } else { " IS NOT NULL" });
            }
            Condition::And(left, right) | Condition::Or(left, right) => {
                left.write(sql, dialect)?;
                sql.push(if matches!(&self.0, Condition::And(..)) {
                    " AND "
                } else {
                    " OR "
                });
                right.write(sql, dialect)?;
            }
            Condition::Not(inner) => {
                sql.push("NOT ");
                inner.write(sql, dialect)?;
            }
        }
        sql.push(")");
        Ok(())
    }
}

/// Use the original numeric or scalar expression for ordering, never the
/// textual representation used to decode a wide integer sum.
pub struct MeasureOrder<M>(Sort<M>);
enum Sort<M> {
    Metric(Term<M>, SortDirection),
    Key(ProjectionOrder<M>),
}
impl<M> MeasureOrder<M> {
    fn direction(&mut self) -> &mut SortDirection {
        match &mut self.0 {
            Sort::Metric(_, direction) => direction,
            Sort::Key(order) => &mut order.direction,
        }
    }

    /// Place NULL groups or metric values before non-NULL results.
    #[must_use]
    pub fn nulls_first(mut self) -> Self {
        self.direction().nulls_first = true;
        self
    }

    /// Restore the default placement after all non-NULL results.
    #[must_use]
    pub fn nulls_last(mut self) -> Self {
        self.direction().nulls_first = false;
        self
    }
}
impl<M> From<ProjectionOrder<M>> for MeasureOrder<M> {
    fn from(order: ProjectionOrder<M>) -> Self {
        Self(Sort::Key(order))
    }
}
impl<M> From<Order<M>> for MeasureOrder<M> {
    fn from(order: Order<M>) -> Self {
        Self(Sort::Key(order.into()))
    }
}

impl<M, T: Ordered, I: Clone + Into<AggregateInput<M>>> Measure<M, T, I> {
    pub fn compare(&self, op: Compare, value: T::Bound) -> Having<M> {
        Having(Condition::Test(self.term(), op, value.scalar()))
    }
    pub fn gte(&self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Gte, value)
    }
    pub fn gt(&self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Gt, value)
    }
    pub fn lt(&self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Lt, value)
    }
    pub fn lte(&self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Lte, value)
    }
    pub fn eq(&self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Eq, value)
    }
    pub fn ne(&self, value: T::Bound) -> Having<M> {
        self.compare(Compare::Ne, value)
    }
    pub fn asc(&self) -> MeasureOrder<M> {
        MeasureOrder(Sort::Metric(self.term(), SortDirection::ASC))
    }
    pub fn desc(&self) -> MeasureOrder<M> {
        MeasureOrder(Sort::Metric(self.term(), SortDirection::DESC))
    }
}
impl<M, T: Ordered, I: Clone + Into<AggregateInput<M>>> Measure<M, Option<T>, I> {
    pub fn is_null(&self) -> Having<M> {
        Having(Condition::Null(self.term(), true))
    }
    pub fn is_not_null(&self) -> Having<M> {
        Having(Condition::Null(self.term(), false))
    }
}

/// A storage query with its group keys chosen. Explicit transactions can
/// pass it to [Transaction::grouped] or [Transaction::grouped_page].
pub type Grouped<M, K> = Groups<M, K, QuerySet<M>>;

/// Group a storage query or an authorized resource. Choose the output with
/// [Self::annotate], then fetch all groups or a page. Any remaining group
/// keys break ties in selection order. NULLs sort last by default.
///
/// The group owns its input, so the plan can outlive a temporary query.
/// Clone a storage query or refine a resource before grouping to keep using
/// the original source. The selector closures run once, before execution.
///
/// ```no_run
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name = "shop.Sale", table = "sale")]
/// struct Sale { id: Key<Self>, currency: String, buyer: String, amount: i64 }
/// # async fn report() -> Result<()> {
/// let total = Sale::AMOUNT.sum().named("total");
/// let buyers = Sale::filter(|s| s.amount.gt(0))
///     .group_by(|s| (s.currency, s.buyer))
///     .annotate(|s| (s.id.count(), total))
///     .order_by_expr(total.desc())
///     .top_per(|s| s.currency, 10);
/// let page = buyers.page((1, 20)).await?;
/// # Ok(())
/// # }
/// ```
pub type Groups<M, K, Q, A = ()> = QuerySet<M, GroupSource<M, K, Q, A>, GroupOutput>;

#[doc(hidden)]
pub struct GroupOutput;

#[doc(hidden)]
pub struct GroupSource<M, K, Q, A> {
    query: Q,
    pub(crate) measures: A,
    pub(crate) keys: K,
    having: Vec<Having<M>>,
    order: Vec<MeasureOrder<M>>,
    limit: Option<u32>,
    partition: Option<(AggregateColumn, u32)>,
}

impl<M: Model> QuerySet<M> {
    /// Group by a column, model-local expression or tuple. This consumes
    /// the current query. Clone it first to build several independent reports.
    pub fn group_by<K: Projected<M>>(self, select: impl FnOnce(&M::Columns) -> K) -> Grouped<M, K>
    where
        M: HasColumns,
    {
        self.group_by_expr(select(M::cols()))
    }

    /// Group by a previously built key or tuple, retaining all predicates.
    pub fn group_by_expr<K: Projected<M>>(self, keys: K) -> Grouped<M, K> {
        Groups::from_keys(self, keys)
    }
}

impl<M: Model, K: Projected<M>, Q> Groups<M, K, Q> {
    pub(crate) fn from_keys(query: Q, keys: K) -> Self {
        Self::from_source(GroupSource {
            query,
            measures: (),
            keys,
            having: vec![],
            order: vec![],
            limit: None,
            partition: None,
        })
    }

    /// Select a measure or tuple of measures for each group. Conditions and
    /// ordering can be applied before or after the measures are chosen.
    pub fn annotate<A: Measures<M>>(
        self,
        select: impl FnOnce(&M::Columns) -> A,
    ) -> Groups<M, K, Q, A>
    where
        M: HasColumns,
    {
        self.annotate_expr(select(M::cols()))
    }

    /// Attach a previously built measure or tuple of measures.
    pub fn annotate_expr<A: Measures<M>>(self, measures: A) -> Groups<M, K, Q, A> {
        let source = self.source;
        Groups::<M, K, Q, A>::from_source(GroupSource {
            query: source.query,
            keys: source.keys,
            measures,
            having: source.having,
            order: source.order,
            limit: source.limit,
            partition: source.partition,
        })
    }
}

impl<M: Model, K: Projected<M>, Q, A> Groups<M, K, Q, A> {
    // A resource executes on its own connection. Only the remaining group
    // expressions can be passed to the already authorized selection.
    pub(crate) fn split(self) -> (Q, Groups<M, K, (), A>) {
        let source = self.source;
        (
            source.query,
            Groups::<M, K, (), A>::from_source(GroupSource {
                query: (),
                keys: source.keys,
                measures: source.measures,
                having: source.having,
                order: source.order,
                limit: source.limit,
                partition: source.partition,
            }),
        )
    }

    /// Repeated HAVING clauses are ANDed. Use .or() within a clause.
    pub fn having(mut self, condition: Having<M>) -> Self {
        self.source.having.push(condition);
        self
    }

    crate::data::order_methods!(MeasureOrder<M>, source);
    crate::data::sort_selectors!(pub for M => Self,MeasureOrder<M>);

    /// Cap the entire result before taking pages, including across partitions.
    pub fn limit(mut self, limit: u32) -> Self {
        self.source.limit = Some(limit);
        self
    }

    /// Take at most `limit` groups for each value of a selected group key.
    /// The output is ordered by partition, then by the stable group order.
    /// An explicit order on the partition key controls its outer order.
    pub fn top_per<T: Store + 'static>(
        self,
        select: impl FnOnce(&M::Columns) -> Column<M, T>,
        limit: u32,
    ) -> Self
    where
        M: HasColumns,
    {
        self.top_per_expr(select(M::cols()), limit)
    }

    /// Partition by a previously selected model column.
    pub fn top_per_expr<T: Store + 'static>(mut self, key: Column<M, T>, limit: u32) -> Self {
        self.source.partition = Some((
            AggregateColumn {
                field: key.field(),
                check: |field| relations::selected(Column::<M, T>::__new(field)).map(drop),
            },
            limit,
        ));
        self
    }

    fn order(
        &self,
        sql: &mut Sql,
        dialect: Dialect,
        keys: &[GroupKey],
        partition: Option<&GroupKey>,
    ) -> Result<SortDirection> {
        sql.push(" ORDER BY ");
        let mut outer = SortDirection::ASC;
        let mut ordered = vec![false; keys.len()];
        let mut separator = "";
        for MeasureOrder(item) in &self.source.order {
            match item {
                Sort::Key(order) => {
                    let index = order.group_position(keys)?;
                    if ordered[index] {
                        continue;
                    }
                    ordered[index] = true;
                    let key = &keys[index];
                    sql.push(separator);
                    order
                        .direction
                        .column(sql, dialect, &key.reference, key.nullable)?;
                    if partition.is_some_and(|p| p.alias == key.alias) {
                        outer = order.direction;
                    }
                }
                Sort::Metric(term, direction) => {
                    sql.push(separator);
                    let nullable = term.spec.op != Reduction::Count;
                    direction.write(sql, dialect, nullable, |sql| term.value(sql, 0, dialect))?;
                }
            }
            separator = ", ";
        }
        for (key, used) in keys.iter().zip(ordered) {
            if !used {
                sql.push(separator);
                SortDirection::ASC.column(sql, dialect, &key.reference, key.nullable)?;
                separator = ", ";
            }
        }
        Ok(outer)
    }

    // The same traversal covers output-independent dependencies for
    // computed group keys and for resource visibility checks.
    fn visit_modifiers(&self, mut visit: impl FnMut(&Term<M>) -> Result<()>) -> Result<()> {
        for condition in &self.source.having {
            condition.visit_terms(&mut visit)?;
        }
        for MeasureOrder(order) in &self.source.order {
            if let Sort::Metric(term, _) = order {
                visit(term)?;
            }
        }
        Ok(())
    }

    pub(crate) fn check_modifiers(
        &self,
        mut check: impl FnMut(&'static crate::data::Field) -> Result<()>,
    ) -> Result<()> {
        // Validate a caller-supplied partition or key before revealing
        // whether that field belongs to the selected group.
        if let Some((column, _)) = &self.source.partition {
            check(column.field)?;
        }
        for order in &self.source.order {
            if let Sort::Key(key) = &order.0
                && let Some(field) = key.group_input()?
            {
                check(field)?;
            }
        }
        self.visit_modifiers(|term| term.visit_local(&mut check))
    }

    fn compile<B: Measures<M>>(
        &self,
        query: &QuerySet<M>,
        dialect: Dialect,
        bound: &BoundMeasures<'_, M, B>,
        window: Option<(i64, i64)>,
    ) -> Result<GroupQuery> {
        let (keys, input) = relations::group_keys::<M, K>(&self.source.keys, dialect)?;
        let partition = self
            .source
            .partition
            .map(|(column, n)| {
                (column.check)(column.field)?;
                let key = keys
                    .iter()
                    .find(|k| k.field == Some(column.field))
                    .ok_or(Error::Invalid("partition must be a group key"))?;
                Ok::<_, Error>((key, n))
            })
            .transpose()?;
        // A bound expression must appear only once. Re-rendering it in
        // GROUP BY produces new PostgreSQL parameters and a different
        // expression. Project it in the scoped input and refer to its alias.
        let computed = input.is_some();
        let mut sql = if let Some(mut sql) = input {
            let mut columns = BTreeSet::new();
            for term in &bound.terms {
                term.columns(&mut columns)?;
            }
            self.visit_modifiers(|term| term.columns(&mut columns))?;
            for column in columns {
                sql.push(", q0.").push(ident(column));
            }
            sql.push(format!(" FROM {} AS q0", ident(M::TABLE)));
            query.predicates(&mut sql, dialect)?;
            sql.push(") ");
            sql
        } else {
            db::query("")
        };
        sql.push(if partition.is_some() {
            "SELECT * FROM (SELECT "
        } else {
            "SELECT "
        });
        for key in &keys {
            sql.push(&key.reference)
                .push(" AS ")
                .push(ident(&key.alias))
                .push(", ");
        }
        let names = outputs(
            &mut sql,
            &bound.terms,
            dialect,
            keys.iter().map(|k| k.alias.to_ascii_lowercase()),
        )?;
        let mut outer = SortDirection::ASC;
        if let Some((key, _)) = partition {
            sql.push(", ROW_NUMBER() OVER (PARTITION BY ")
                .push(&key.reference);
            outer = self.order(&mut sql, dialect, &keys, Some(key))?;
            sql.push(") AS \"$position\"");
        }
        if computed {
            sql.push(" FROM \"$group_input\" AS q0");
        } else {
            sql.push(format!(" FROM {} AS q0", ident(M::TABLE)));
            query.predicates(&mut sql, dialect)?;
        }
        let columns = keys
            .iter()
            .map(|k| k.reference.as_str())
            .collect::<Vec<_>>();
        sql.push(" GROUP BY ").push(columns.join(", "));
        for (i, condition) in self.source.having.iter().enumerate() {
            sql.push(if i == 0 { " HAVING " } else { " AND " });
            condition.write(&mut sql, dialect)?;
        }
        if let Some((key, count)) = partition {
            let alias = ident(&key.alias);
            sql.push(") AS ranked WHERE \"$position\" <= ")
                .push_bind(i64::from(count))
                .push(" ORDER BY ");
            outer.column(&mut sql, dialect, &alias, key.nullable)?;
            sql.push(", \"$position\"");
        } else {
            self.order(&mut sql, dialect, &keys, None)?;
        }
        match window {
            Some((limit, offset)) => {
                let available = self
                    .source
                    .limit
                    .map_or(limit, |n| (i64::from(n) - offset).clamp(0, limit));
                sql.push(" LIMIT ")
                    .push_bind(available)
                    .push(" OFFSET ")
                    .push_bind(offset);
            }
            None => {
                if let Some(limit) = self.source.limit {
                    sql.push(" LIMIT ").push_bind(i64::from(limit));
                }
            }
        }
        check_binds(&sql, dialect)?;
        Ok(GroupQuery {
            sql,
            key_names: keys.into_iter().map(|key| key.alias).collect(),
            names,
        })
    }
}

struct GroupQuery {
    sql: Sql,
    key_names: Vec<String>,
    names: Vec<String>,
}

impl Transaction {
    /// Inspect the exact scoped, bound query used by [Self::grouped].
    pub fn preview_grouped<M: Model, K: Projected<M>, A: Measures<M>>(
        &mut self,
        group: &Grouped<M, K>,
        measures: &A,
    ) -> Result<SqlPreview> {
        let query = self.prepare(&group.source.query)?;
        let dialect = self.connection_mut().dialect();
        let plan = group.compile(&query, dialect, &BoundMeasures::new(measures), None)?;
        Ok(SqlPreview {
            bind_count: plan.sql.bind_count(),
            sql: plan.sql.preview_sql(dialect)?,
        })
    }

    /// Explain the same scoped reduction as [Self::grouped].
    pub async fn explain_grouped<M: Model, K: Projected<M>, A: Measures<M>>(
        &mut self,
        group: &Grouped<M, K>,
        measures: &A,
    ) -> Result<QueryPlan> {
        let query = self.prepare(&group.source.query)?;
        let conn = self.connection_mut();
        group
            .compile(&query, conn.dialect(), &BoundMeasures::new(measures), None)?
            .sql
            .explain(conn)
            .await
    }

    /// Reduce matching rows at the selected key grain in one SQL statement.
    pub async fn grouped<M: Model, K: Projected<M>, A: Measures<M>>(
        &mut self,
        group: Grouped<M, K>,
        measures: A,
    ) -> Result<Vec<(K::Output, A::Output)>> {
        let query = self.prepare(&group.source.query)?;
        group
            .read_on(
                &query,
                self.connection_mut(),
                &BoundMeasures::new(&measures),
            )
            .await
    }

    /// Page reduced groups with one lookahead row, after HAVING and top_per.
    pub async fn grouped_page<M: Model, K: Projected<M>, A: Measures<M>>(
        &mut self,
        group: Grouped<M, K>,
        measures: A,
        number: u32,
        size: u32,
    ) -> Result<Page<(K::Output, A::Output)>> {
        let query = self.prepare(&group.source.query)?;
        group
            .page_on(
                &query,
                self.connection_mut(),
                BoundMeasures::new(&measures),
                number,
                size,
            )
            .await
    }
}

impl<M: Model, K: Projected<M>> Groups<M, K, &QuerySet<M>> {
    /// Reserve the parameters of the actual reduction, including values in
    /// conditional measures, before adding a batch of parent keys.
    pub(crate) fn parent_batch_width<A: Measures<M>>(
        &self,
        dialect: Dialect,
        bound: &BoundMeasures<'_, M, A>,
    ) -> Result<usize> {
        let plan = self.compile(self.source.query, dialect, bound, None)?;
        relations::batch_width(dialect, plan.sql.bind_count())
    }
}

impl<M: Model, K: Projected<M>, Q, Output> Groups<M, K, Q, Output> {
    pub(crate) async fn read_on<A: Measures<M>>(
        &self,
        query: &QuerySet<M>,
        conn: &mut db::Conn,
        bound: &BoundMeasures<'_, M, A>,
    ) -> Result<Vec<(K::Output, A::Output)>> {
        let GroupQuery {
            sql,
            key_names,
            names,
        } = self.compile(query, conn.dialect(), bound, None)?;
        sql.collect_rows(conn, |row| {
            let row = Row(row);
            Ok((
                K::decode(&row, &mut key_names.iter())?,
                bound.measures.decode(&row, &mut names.iter())?,
            ))
        })
        .await
    }

    pub(crate) async fn page_on<A: Measures<M>>(
        &self,
        query: &QuerySet<M>,
        conn: &mut db::Conn,
        bound: BoundMeasures<'_, M, A>,
        number: u32,
        size: u32,
    ) -> Result<Page<(K::Output, A::Output)>> {
        let GroupQuery {
            sql,
            key_names,
            names,
        } = self.compile(query, conn.dialect(), &bound, Some(paging(number, size)?))?;
        let rows = sql.fetch_all(conn).await?;
        decode_page(rows, number, size, |row| {
            Ok((
                K::decode(row, &mut key_names.iter())?,
                bound.measures.decode(row, &mut names.iter())?,
            ))
        })
    }
}

impl<M: Model, K: Projected<M>, A: Measures<M>> Groups<M, K, QuerySet<M>, A> {
    /// Reduce the complete selection on the active app or transaction.
    pub async fn all(&self) -> Result<Vec<(K::Output, A::Output)>> {
        crate::data::current::access(crate::db::TxMode::Snapshot, async |tx| {
            let query = tx.prepare(&self.source.query)?;
            self.read_on(
                &query,
                tx.connection_mut(),
                &BoundMeasures::new(&self.source.measures),
            )
            .await
        })
        .await
    }

    /// Read a page of groups after HAVING, ranking and the overall cap.
    pub async fn page(&self, (number, size): (u32, u32)) -> Result<Page<(K::Output, A::Output)>> {
        crate::data::current::access(crate::db::TxMode::Snapshot, async |tx| {
            let query = tx.prepare(&self.source.query)?;
            self.page_on(
                &query,
                tx.connection_mut(),
                BoundMeasures::new(&self.source.measures),
                number,
                size,
            )
            .await
        })
        .await
    }
}
