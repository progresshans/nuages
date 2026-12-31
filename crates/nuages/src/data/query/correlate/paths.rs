//! Independent reductions over typed relationship paths. Start at the
//! target table, then test membership in each preceding step. A target is
//! reduced once per parent even if multiple intermediate rows lead to it.
use super::super::{Scope, bind_key};
use super::*;
use crate::data::{
    Average, Filter, HasColumns, Summable,
    paths::{Collection, Count, Declared, FieldPath, Path},
};

/// A reduction on a related field. The target type determines numeric
/// precision and nullability, the path determines the outer model.
pub struct PathMeasure<P: Path, T, I = AggregateColumn> {
    metric: Measure<P::Target, T, I>,
}

impl<P: Path, T, I: Clone> Clone for PathMeasure<P, T, I> {
    fn clone(&self) -> Self {
        Self {
            metric: self.metric.clone(),
        }
    }
}

impl<P: Path, T, I> PathMeasure<P, T, I> {
    /// Limit only this metric. Its target condition does not remove parents.
    pub fn filter<F: Into<Filter<P::Target>>>(
        self,
        select: impl FnOnce(&<P::Target as HasColumns>::Columns) -> F,
    ) -> PathMeasure<P, T, AggregateInput<P::Target>>
    where
        P::Target: HasColumns,
        I: Into<AggregateInput<P::Target>>,
    {
        PathMeasure {
            metric: self.metric.filter(select(P::Target::cols()).into()),
        }
    }

    /// Deduplicate measured values, in addition to the target identities
    /// already deduplicated by relation membership.
    pub fn distinct(self) -> Self {
        Self {
            metric: self.metric.distinct(),
        }
    }

    pub fn named(self, name: &'static str) -> Self {
        Self {
            metric: self.metric.named(name),
        }
    }
}

// Root foreign keys are local selectors, not an independent set of rows.
pub trait Related: Path {}
impl<P: Path, T, const N: usize> Related for FieldPath<P, T, N> where Self: Path {}
impl<P, T, const N: usize> Related for Collection<P, T, N> where Self: Path {}

impl<P: Related, T: Store + 'static, const N: usize> FieldPath<P, T, N> {
    /// Count non-NULL values of this field among the related targets.
    pub fn count(self) -> PathMeasure<P, i64> {
        PathMeasure {
            metric: self.column().count(),
        }
    }
}

impl<P: Related, T: Summable + 'static, const N: usize> FieldPath<P, T, N> {
    pub fn sum(self) -> PathMeasure<P, Option<T::Number>> {
        PathMeasure {
            metric: self.column().sum(),
        }
    }

    pub fn avg(self) -> PathMeasure<P, Option<Average>> {
        PathMeasure {
            metric: self.column().avg(),
        }
    }
}

impl AnnotationList<'_> {
    fn path<P: Path>(
        &mut self,
        alias: String,
        sum: bool,
        project: impl FnOnce(&mut Sql, usize, Dialect, bool) -> Result<()>,
    ) -> Result<()> {
        let mut edges = Vec::new();
        P::edges(&mut edges);
        if edges.is_empty() {
            return Err(Error::Invalid("expected a relationship path"));
        }
        // A through table is a real model, including when neither endpoint
        // has any scope requirement. Check it before binding any query.
        for edge in &edges {
            if !self.transaction.storage.direct.contains(&edge.model) {
                return Err(Error::Forbidden);
            }
            (edge.validate)(edge.via)?;
        }
        let scope = self
            .transaction
            .organization()
            .map(|(table, key)| Scope { table, key });
        self.expression(alias, sum, |_, sql, dialect, native| {
            sql.push(", (SELECT ");
            project(sql, edges.len(), dialect, native)?;
            for (parent, edge) in edges.iter().enumerate().rev() {
                let level = parent + 1;
                sql.push(" FROM ")
                    .push(ident(edge.table))
                    .push(format!(" AS q{level} WHERE "));
                if let Some((field, key)) = (edge.restriction)(scope)? {
                    sql.push(format!("q{level}.{} = ", ident(field.column)));
                    bind_key(sql, key, dialect, field.native);
                    sql.push(" AND ");
                }
                let (source, target) = if edge.forward {
                    (edge.via.column, "id")
                } else {
                    ("id", edge.via.column)
                };
                sql.push(format!("q{level}.{}", ident(target)));
                sql.push(if parent == 0 { " = " } else { " IN (SELECT " });
                sql.push(format!("q{parent}.{}", ident(source)));
            }
            sql.push(")".repeat(edges.len()));
            Ok(())
        })
    }
}

impl<P, T, const I: usize> sealed::Sealed for Count<P, T, I> {}
impl<P: Path, T: Model, const I: usize> Annotations<P::Root> for Count<P, T, I>
where
    P::Target: Declared<T, I>,
{
    type Output = i64;
    type Keys<D> = Metric<P::Root, D, i64>;
    fn keys<D>(slots: &mut MetricSlots) -> Self::Keys<D> {
        slots.next()
    }
    fn append(&self, list: &mut AnnotationList<'_>) -> Result<()> {
        list.path::<Collection<P, T, I>>(
            format!("$metric{}", list.aliases.len()),
            false,
            |sql, _, _, _| {
                sql.push("COUNT(*)");
                Ok(())
            },
        )
    }
    fn decode(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<i64> {
        i64::read(row, aliases.next().ok_or(Error::Internal)?)
    }
}

impl<P: Path, T, I> sealed::Sealed for PathMeasure<P, T, I> {}
impl<P: Path, T: Send, I: Clone + Into<AggregateInput<P::Target>> + Send + Sync>
    Annotations<P::Root> for PathMeasure<P, T, I>
{
    type Output = T;
    type Keys<D> = Metric<P::Root, D, T>;
    fn keys<D>(slots: &mut MetricSlots) -> Self::Keys<D> {
        slots.next()
    }
    fn append(&self, list: &mut AnnotationList<'_>) -> Result<()> {
        let term = self.metric.term();
        list.path::<P>(
            term.spec.name(list.aliases.len())?,
            term.spec.wide_sum(),
            |sql, level, dialect, native| {
                if native {
                    term.value(sql, level, dialect)
                } else {
                    term.project(sql, level, dialect)
                }
            },
        )
    }
    fn decode(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        (self.metric.read)(row, aliases.next().ok_or(Error::Internal)?)
    }
}
