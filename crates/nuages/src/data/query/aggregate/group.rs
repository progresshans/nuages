//! Keep group selection and ranking in SQL. Ranking is computed after
//! HAVING; neither an input order nor a client-side sort can truncate a group.
use super::super::{
    Column, Compare, Dialect, Field, Kind, Model, Ordered, Page, Query, Row, Scalar, Selection,
    Sql, Store, bind, db, decode_page, ident, order_term, paging, relations,
};
use super::{
    AggregateColumn, AggregateInput, Measure, Measures, Reduction, Term, aggregate_error,
    check_binds, outputs,
};
use crate::{
    Error, Result,
    data::{SqlPreview, Transaction},
};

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
    fn write(&self, sql: &mut Sql, dialect: Dialect) -> Result<()> {
        sql.push("(");
        match &self.0 {
            Condition::Test(term, comparison, value) => {
                term.value(sql, 0, dialect)?;
                sql.push(comparison.sql());
                bind(sql, term.input.column.field, value)?;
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
pub struct MeasureOrder<M> {
    term: Term<M>,
    descending: bool,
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
        MeasureOrder {
            term: self.term(),
            descending: false,
        }
    }
    pub fn desc(&self) -> MeasureOrder<M> {
        MeasureOrder {
            term: self.term(),
            descending: true,
        }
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
    /// A column or tuple of columns at the desired result grain.
    pub fn group_by<K: Selection<M>>(&self, keys: K) -> Grouped<'_, M, K> {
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

impl<M: Model, K: Selection<M>> Grouped<'_, M, K> {
    /// Repeated HAVING clauses are ANDed. Use .or() within a clause.
    pub fn having(mut self, condition: Having<M>) -> Self {
        self.having.push(condition);
        self
    }

    /// Order by a metric, with NULL last. All group keys are final tie-breakers.
    pub fn order_by(mut self, order: MeasureOrder<M>) -> Self {
        self.order.push(order);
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

    fn order(&self, sql: &mut Sql, dialect: Dialect, keys: &[&'static Field]) -> Result<()> {
        sql.push(" ORDER BY ");
        for metric in &self.order {
            let term = &metric.term;
            let nullable = term.spec.op != Reduction::Count;
            if dialect == Dialect::MySql && nullable {
                sql.push("CASE WHEN ");
                term.value(sql, 0, dialect)?;
                sql.push(" IS NULL THEN 1 ELSE 0 END, ");
            }
            term.value(sql, 0, dialect)?;
            sql.push(if metric.descending { " DESC" } else { " ASC" });
            if dialect != Dialect::MySql && nullable {
                sql.push(" NULLS LAST");
            }
            sql.push(", ");
        }
        for (i, key) in keys.iter().enumerate() {
            if i > 0 {
                sql.push(", ");
            }
            order_term(sql, dialect, 0, key, false, key.nullable)?;
        }
        Ok(())
    }

    fn compile<A: Measures<M>>(
        &self,
        query: &Query<M>,
        dialect: Dialect,
        measures: &A,
        window: Option<(i64, i64)>,
    ) -> Result<GroupQuery<K::Output>> {
        let mut keys = Vec::new();
        self.keys.fields(&mut keys)?;
        if keys.iter().any(|f| f.kind == Kind::Document) {
            return Err(Error::Invalid("JSON document grouping"));
        }
        let partition = self
            .partition
            .map(|(key, n)| {
                (key.check)(key.field)?;
                let i = keys
                    .iter()
                    .position(|f| *f == key.field)
                    .ok_or(Error::Invalid("partition must be a group key"))?;
                Ok::<_, Error>((key.field, i, n))
            })
            .transpose()?;
        let selected = relations::select::<M, K>(self.keys, 0, "group")?;
        let mut sql = db::query(if partition.is_some() {
            "SELECT * FROM (SELECT "
        } else {
            "SELECT "
        });
        sql.push(selected.sql.clone()).push(", ");
        let names = outputs(&mut sql, measures, dialect)?;
        if let Some((key, _, _)) = partition {
            sql.push(format!(
                ", ROW_NUMBER() OVER (PARTITION BY q0.{}",
                ident(key.column)
            ));
            self.order(&mut sql, dialect, &keys)?;
            sql.push(") AS \"$position\"");
        }
        sql.push(format!(" FROM {} AS q0", ident(M::TABLE)));
        query.predicates(&mut sql, dialect)?;
        let columns = keys
            .iter()
            .map(|f| format!("q0.{}", ident(f.column)))
            .collect::<Vec<_>>();
        sql.push(" GROUP BY ").push(columns.join(", "));
        for (i, condition) in self.having.iter().enumerate() {
            sql.push(if i == 0 { " HAVING " } else { " AND " });
            condition.write(&mut sql, dialect)?;
        }
        if let Some((field, index, count)) = partition {
            let key = ident(&format!("$group{index}"));
            sql.push(") AS ranked WHERE \"$position\" <= ")
                .push_bind(i64::from(count))
                .push(" ORDER BY ");
            if field.nullable {
                sql.push(format!("CASE WHEN {key} IS NULL THEN 1 ELSE 0 END, "));
            }
            sql.push(key).push(", \"$position\"");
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
            selected,
            names,
        })
    }
}

struct GroupQuery<K> {
    sql: Sql,
    selected: relations::Selected<K>,
    names: Vec<String>,
}

impl Transaction {
    /// Inspect the exact scoped, bound query used by [Self::grouped].
    pub fn preview_grouped<M: Model, K: Selection<M>, A: Measures<M>>(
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
    pub async fn grouped<M: Model, K: Selection<M>, A: Measures<M>>(
        &mut self,
        group: Grouped<'_, M, K>,
        measures: A,
    ) -> Result<Vec<(K::Output, A::Output)>> {
        let query = self.prepare(group.query)?;
        let conn = self.connection_mut();
        let GroupQuery {
            sql,
            selected,
            names,
        } = group.compile(&query, conn.dialect(), &measures, None)?;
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

    /// Page reduced groups with one lookahead row, after HAVING and top_per.
    pub async fn grouped_page<M: Model, K: Selection<M>, A: Measures<M>>(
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
            selected,
            names,
        } = group.compile(
            &query,
            conn.dialect(),
            &measures,
            Some(paging(number, size)?),
        )?;
        let rows = sql.fetch_all(conn).await.map_err(aggregate_error)?;
        decode_page(rows, number, size, |row| {
            Ok((
                selected.read(row)?,
                measures.decode(row, &mut names.iter())?,
            ))
        })
    }
}
