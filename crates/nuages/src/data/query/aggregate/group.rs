//! Keep group selection and ranking in SQL. Ranking is computed after
//! HAVING; neither an input order nor a client-side sort can truncate a group.
use super::super::{
    Column, Compare, Dialect, Model, Order, Ordered, Page, Projected, ProjectionOrder, Query, Row,
    Scalar, Sql, Store, bind_value, db, decode_page, ident, order_value, paging, relations,
    relations::GroupKey,
};
use super::{
    AggregateColumn, AggregateInput, Measure, Measures, Reduction, Term, check_binds, outputs,
};
use crate::{
    Error, Result,
    data::{SqlPreview, Transaction},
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
    fn columns(&self, columns: &mut BTreeSet<&'static str>) -> Result<()> {
        match &self.0 {
            Condition::Test(term, ..) | Condition::Null(term, ..) => term.columns(columns),
            Condition::And(left, right) | Condition::Or(left, right) => {
                left.columns(columns)?;
                right.columns(columns)
            }
            Condition::Not(inner) => inner.columns(columns),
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
    Metric(Term<M>, bool),
    Key(ProjectionOrder<M>),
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
        MeasureOrder(Sort::Metric(self.term(), false))
    }
    pub fn desc(&self) -> MeasureOrder<M> {
        MeasureOrder(Sort::Metric(self.term(), true))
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

pub struct Grouped<'a, M, K> {
    query: &'a Query<M>,
    keys: K,
    having: Vec<Having<M>>,
    order: Vec<MeasureOrder<M>>,
    limit: Option<u32>,
    partition: Option<(AggregateColumn, u32)>,
}

impl<M: Model> Query<M> {
    /// A column, model-local expression or tuple at the desired result grain.
    pub fn group_by<K: Projected<M>>(&self, keys: K) -> Grouped<'_, M, K> {
        Grouped {
            query: self,
            keys,
            having: vec![],
            order: vec![],
            limit: None,
            partition: None,
        }
    }
}

impl<M: Model, K: Projected<M>> Grouped<'_, M, K> {
    /// Repeated HAVING clauses are ANDed. Use .or() within a clause.
    pub fn having(mut self, condition: Having<M>) -> Self {
        self.having.push(condition);
        self
    }

    /// Order by a metric or selected key, with NULL last. Any remaining
    /// group keys are final tie-breakers in projection order.
    pub fn order_by(mut self, order: impl Into<MeasureOrder<M>>) -> Self {
        self.order.push(order.into());
        self
    }

    /// Cap the entire result before taking pages, including across partitions.
    pub fn limit(mut self, limit: u32) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Take at most `limit` groups for each value of a selected group key.
    /// The output is ordered by partition, then by the stable group order.
    pub fn top_per<T: Store + 'static>(mut self, key: Column<M, T>, limit: u32) -> Self {
        self.partition = Some((
            AggregateColumn {
                field: key.field(),
                check: |field| relations::selected(Column::<M, T>::__new(field)).map(drop),
            },
            limit,
        ));
        self
    }

    fn order(&self, sql: &mut Sql, dialect: Dialect, keys: &[GroupKey]) -> Result<()> {
        sql.push(" ORDER BY ");
        let mut ordered = vec![false; keys.len()];
        let mut separator = "";
        for MeasureOrder(item) in &self.order {
            match item {
                Sort::Key(order) => {
                    let (index, desc) = order.group_position(keys)?;
                    if ordered[index] {
                        continue;
                    }
                    ordered[index] = true;
                    let key = &keys[index];
                    sql.push(separator);
                    order_value(sql, dialect, &key.reference, desc, key.nullable);
                }
                Sort::Metric(term, descending) => {
                    sql.push(separator);
                    let nullable = term.spec.op != Reduction::Count;
                    if dialect == Dialect::MySql && nullable {
                        sql.push("CASE WHEN ");
                        term.value(sql, 0, dialect)?;
                        sql.push(" IS NULL THEN 1 ELSE 0 END, ");
                    }
                    term.value(sql, 0, dialect)?;
                    sql.push(if *descending { " DESC" } else { " ASC" });
                    if dialect != Dialect::MySql && nullable {
                        sql.push(" NULLS LAST");
                    }
                }
            }
            separator = ", ";
        }
        for (key, used) in keys.iter().zip(ordered) {
            if !used {
                sql.push(separator);
                order_value(sql, dialect, &key.reference, false, key.nullable);
                separator = ", ";
            }
        }
        Ok(())
    }

    fn compile<A: Measures<M>>(
        &self,
        query: &Query<M>,
        dialect: Dialect,
        measures: &A,
        window: Option<(i64, i64)>,
    ) -> Result<GroupQuery> {
        let (keys, input) = relations::group_keys::<M, K>(&self.keys, dialect)?;
        let partition = self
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
        let mut terms = Vec::new();
        measures.terms(&mut terms);
        // A bound expression must appear only once. Re-rendering it in
        // GROUP BY produces new PostgreSQL parameters and a different
        // expression. Project it in the scoped input and refer to its alias.
        let computed = input.is_some();
        let mut sql = if let Some(mut sql) = input {
            let mut columns = BTreeSet::new();
            for term in &terms {
                term.columns(&mut columns)?;
            }
            for condition in &self.having {
                condition.columns(&mut columns)?;
            }
            for MeasureOrder(order) in &self.order {
                if let Sort::Metric(term, _) = order {
                    term.columns(&mut columns)?;
                }
            }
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
            &terms,
            dialect,
            keys.iter().map(|k| k.alias.to_ascii_lowercase()),
        )?;
        if let Some((key, _)) = partition {
            sql.push(", ROW_NUMBER() OVER (PARTITION BY ")
                .push(&key.reference);
            self.order(&mut sql, dialect, &keys)?;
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
        for (i, condition) in self.having.iter().enumerate() {
            sql.push(if i == 0 { " HAVING " } else { " AND " });
            condition.write(&mut sql, dialect)?;
        }
        if let Some((key, count)) = partition {
            let alias = ident(&key.alias);
            sql.push(") AS ranked WHERE \"$position\" <= ")
                .push_bind(i64::from(count))
                .push(" ORDER BY ");
            if key.nullable {
                sql.push(format!("CASE WHEN {alias} IS NULL THEN 1 ELSE 0 END, "));
            }
            sql.push(alias).push(", \"$position\"");
        } else {
            self.order(&mut sql, dialect, &keys)?;
        }
        match window {
            Some((limit, offset)) => {
                let available = self
                    .limit
                    .map_or(limit, |n| (i64::from(n) - offset).clamp(0, limit));
                sql.push(" LIMIT ")
                    .push_bind(available)
                    .push(" OFFSET ")
                    .push_bind(offset);
            }
            None => {
                if let Some(limit) = self.limit {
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
        group: &Grouped<'_, M, K>,
        measures: &A,
    ) -> Result<SqlPreview> {
        let query = self.prepare(group.query)?;
        let dialect = self.connection_mut().dialect();
        let plan = group.compile(&query, dialect, measures, None)?;
        Ok(SqlPreview {
            bind_count: plan.sql.bind_count(),
            sql: plan.sql.preview_sql(dialect)?,
        })
    }

    /// Reduce matching rows at the selected key grain in one SQL statement.
    pub async fn grouped<M: Model, K: Projected<M>, A: Measures<M>>(
        &mut self,
        group: Grouped<'_, M, K>,
        measures: A,
    ) -> Result<Vec<(K::Output, A::Output)>> {
        let query = self.prepare(group.query)?;
        let conn = self.connection_mut();
        let GroupQuery {
            sql,
            key_names,
            names,
        } = group.compile(&query, conn.dialect(), &measures, None)?;
        sql.fetch_all(conn)
            .await?
            .into_iter()
            .map(|row| {
                let row = Row(row);
                Ok((
                    K::decode(&row, &mut key_names.iter())?,
                    measures.decode(&row, &mut names.iter())?,
                ))
            })
            .collect()
    }

    /// Page reduced groups with one lookahead row, after HAVING and top_per.
    pub async fn grouped_page<M: Model, K: Projected<M>, A: Measures<M>>(
        &mut self,
        group: Grouped<'_, M, K>,
        measures: A,
        number: u32,
        size: u32,
    ) -> Result<Page<(K::Output, A::Output)>> {
        let query = self.prepare(group.query)?;
        let conn = self.connection_mut();
        let GroupQuery {
            sql,
            key_names,
            names,
        } = group.compile(
            &query,
            conn.dialect(),
            &measures,
            Some(paging(number, size)?),
        )?;
        let rows = sql.fetch_all(conn).await?;
        decode_page(rows, number, size, |row| {
            Ok((
                K::decode(row, &mut key_names.iter())?,
                measures.decode(row, &mut names.iter())?,
            ))
        })
    }
}
