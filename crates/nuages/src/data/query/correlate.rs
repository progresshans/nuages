//! Independent correlated aggregates and top rows. Projecting a second
//! collection cannot change the count or total of the first one.
use super::{
    Column, Field, Marker, Measure, Model, Page, Projection, QuerySet, Relation, Row,
    ScalarSubquery, Selection, Sql, Store,
    aggregate::{AggregateColumn, AggregateInput, Spec, Term, check_binds},
    db, decode_page, ident, paging, relations,
};
use crate::{
    Error, Result,
    data::{ProjectionSpan, Transaction},
    db::Dialect,
};
mod annotated;
mod paths;
pub use annotated::Annotated;
pub use paths::PathMeasure;
use std::{collections::BTreeSet, marker::PhantomData, slice::Iter};

#[derive(Clone, Copy)]
enum Output<I> {
    Aggregate(Spec, I),
    First(&'static Field, fn(&'static Field) -> Result<()>),
}

/// A single result from the visible children of a parent. A scalar
/// subquery is evaluated in the database alongside the parent page.
pub struct Correlated<'q, P, C, T, I = AggregateColumn> {
    query: &'q QuerySet<C>,
    via: &'static Field,
    validate: fn(&'static Field) -> Result<()>,
    output: Output<I>,
    read: fn(&Row, &str) -> Result<T>,
    parent: Marker<P>,
}
impl<P, C, T, I: Copy> Copy for Correlated<'_, P, C, T, I> {}
impl<P, C, T, I: Clone> Clone for Correlated<'_, P, C, T, I> {
    fn clone(&self) -> Self {
        Self {
            query: self.query,
            via: self.via,
            validate: self.validate,
            output: self.output.clone(),
            read: self.read,
            parent: PhantomData,
        }
    }
}

impl<C: Model> QuerySet<C> {
    fn correlate<P: Model, T, I, R: Relation<P> + Store + 'static>(
        &self,
        via: Column<C, R>,
        output: Output<I>,
        read: fn(&Row, &str) -> Result<T>,
    ) -> Correlated<'_, P, C, T, I> {
        Correlated {
            query: self,
            via: via.field(),
            validate: |field| relations::reference::<C, P>(Column::<C, R>::__new(field)).map(drop),
            output,
            read,
            parent: PhantomData,
        }
    }
    /// Annotate each parent with a reduction over this child query.
    pub fn related_measure<P: Model, T, I>(
        &self,
        via: Column<C, impl Relation<P> + Store + 'static>,
        measure: Measure<C, T, I>,
    ) -> Correlated<'_, P, C, T, I> {
        self.correlate(
            via,
            Output::Aggregate(measure.spec, measure.input),
            measure.read,
        )
    }
    /// Select a required child column using this query's order and its key
    /// tie-breaker. A parent with no matching visible child receives None.
    pub fn related_first<P: Model, T: Store + 'static>(
        &self,
        via: Column<C, impl Relation<P> + Store + 'static>,
        column: Column<C, T>,
    ) -> Correlated<'_, P, C, Option<T>> {
        self.correlate(
            via,
            Output::First(column.field(), |field| {
                relations::selected(Column::<C, T>::__new(field))?;
                if T::NULLABLE {
                    return Err(Error::Invalid("related_first needs a non-null column"));
                }
                Ok(())
            }),
            Option::<T>::read,
        )
    }
}

#[doc(hidden)]
pub struct AnnotationList<'a> {
    transaction: &'a mut Transaction,
    dialect: Dialect,
    aliases: Vec<String>,
    names: BTreeSet<String>,
    sql: &'a mut Sql,
}

mod sealed {
    pub trait Sealed {}
}
pub trait Annotations<P>: sealed::Sealed + Send + Sync {
    type Output: Send;
    #[doc(hidden)]
    fn append(&self, list: &mut AnnotationList<'_>) -> Result<()>;
    #[doc(hidden)]
    fn decode(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output>;
}

impl<P, C, T> sealed::Sealed for ScalarSubquery<'_, P, C, T> {}
impl<P: Model, C: Model, T: Store + Send> Annotations<P> for ScalarSubquery<'_, P, C, T> {
    type Output = Option<T>;

    fn append(&self, list: &mut AnnotationList<'_>) -> Result<()> {
        let alias = format!("$first{}", list.aliases.len());
        self.select(list.transaction, list.sql, list.dialect)?;
        list.finish(alias)
    }

    fn decode(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output> {
        Option::<T>::read(row, aliases.next().ok_or(Error::Internal)?)
    }
}

impl<P, C, T, I> sealed::Sealed for Correlated<'_, P, C, T, I> {}
impl<P: Model, C: Model, T: Send, I: Clone + Into<AggregateInput<C>> + Send + Sync> Annotations<P>
    for Correlated<'_, P, C, T, I>
{
    type Output = T;
    fn append(&self, list: &mut AnnotationList<'_>) -> Result<()> {
        let child = list.transaction.prepare(self.query)?;
        // Check the caller's filters and order on the original source.
        // The scope key added by the transaction may itself be private.
        self.query.validate_child()?;
        (self.validate)(self.via)?;
        let i = list.aliases.len();
        let sql = &mut *list.sql;
        sql.push(", (SELECT ");
        let alias = match &self.output {
            Output::Aggregate(spec, input) => {
                let term = Term::<C> {
                    spec: *spec,
                    input: input.clone().into(),
                };
                term.project(sql, 1, list.dialect)?;
                spec.name(i)?
            }
            Output::First(field, check) => {
                check(field)?;
                sql.push(field.expression(list.dialect, 1));
                format!("$first{i}")
            }
        };
        sql.push(format!(
            " FROM {} AS q1 WHERE q1.{} = q0.id AND ",
            ident(C::TABLE),
            ident(self.via.column)
        ));
        child.conditions(sql, list.dialect, 1)?;
        if matches!(self.output, Output::First(..)) {
            sql.push(" ORDER BY ");
            child.order_terms(sql, list.dialect, 1)?;
            sql.push(" LIMIT 1");
        }
        sql.push(")");
        list.finish(alias)
    }
    fn decode(&self, row: &Row, aliases: &mut Iter<'_, String>) -> Result<T> {
        (self.read)(row, aliases.next().ok_or(Error::Internal)?)
    }
}
macro_rules! annotations{
    ($($t:ident:$index:tt),+) => {
        impl<$($t:sealed::Sealed),+> sealed::Sealed for ($($t,)+) {}
        impl<M,$($t:Annotations<M>),+> Annotations<M> for ($($t,)+) {
            type Output=($($t::Output,)+);
            fn append(&self,list:&mut AnnotationList<'_>)->Result<()>{
                $(self.$index.append(list)?;)+ Ok(())
            }
            fn decode(&self,row:&Row,aliases:&mut Iter<'_,String>)->Result<Self::Output>{
                Ok(($(self.$index.decode(row,aliases)?,)+))
            }
        }
    }
}
annotations!(A:0);
annotations!(A:0,B:1);
annotations!(A:0,B:1,C:2);
annotations!(A:0,B:1,C:2,D:3);
annotations!(A:0,B:1,C:2,D:3,E:4);
annotations!(A:0,B:1,C:2,D:3,E:4,F:5);

impl AnnotationList<'_> {
    fn finish(&mut self, alias: String) -> Result<()> {
        if !self.names.insert(alias.to_ascii_lowercase()) {
            return Err(Error::Invalid("duplicate annotation alias"));
        }
        self.sql.push(" AS ").push(ident(&alias));
        self.aliases.push(alias);
        Ok(())
    }
}

struct AnnotationPlan {
    sql: Sql,
    aliases: Vec<String>,
}

impl AnnotationPlan {
    // Both explicit projections and full-model results append their
    // annotations to the same authorized parent query before pagination.
    fn compile<M: Model, A: Annotations<M>>(
        tx: &mut Transaction,
        parent: &QuerySet<M>,
        annotations: &A,
        columns: Option<String>,
        window: ProjectionSpan,
    ) -> Result<Self> {
        let parent = tx.prepare(parent)?;
        let dialect = tx.connection_mut().dialect();
        let (mut sql, names) = if let Some(columns) = columns {
            (db::query(format!("SELECT {columns}")), BTreeSet::new())
        } else {
            (
                parent.row_projection(dialect, M::FIELDS.iter(), &[], None)?,
                M::FIELDS
                    .iter()
                    .map(|field| field.column.to_ascii_lowercase())
                    .collect(),
            )
        };
        let aliases = {
            let mut list = AnnotationList {
                transaction: tx,
                sql: &mut sql,
                dialect,
                aliases: vec![],
                names,
            };
            annotations.append(&mut list)?;
            list.aliases
        };
        parent.row_source(&mut sql, dialect, &[], None)?;
        parent.order(&mut sql, dialect)?;
        match window {
            ProjectionSpan::Rows(bounds) => bounds.apply(&mut sql, dialect),
            ProjectionSpan::Page(number, size) => {
                let (limit, offset) = paging(number, size)?;
                sql.push(" LIMIT ")
                    .push_bind(limit)
                    .push(" OFFSET ")
                    .push_bind(offset);
            }
        }
        check_binds(&sql, dialect)?;
        Ok(Self { sql, aliases })
    }
}

impl Transaction {
    /// Return one row per authorized parent, even when a child query is empty.
    pub async fn annotate_page<M: Model, S: Selection<M>, A: Annotations<M>>(
        &mut self,
        source: Projection<'_, M, S>,
        annotations: A,
        number: u32,
        size: u32,
    ) -> Result<Page<(S::Output, A::Output)>> {
        let fields = relations::select::<M, S>(source.selection, 0, "parent")?;
        let columns = fields.sql(self.connection_mut().dialect());
        let plan = AnnotationPlan::compile(
            self,
            source.query,
            &annotations,
            Some(columns),
            ProjectionSpan::Page(number, size),
        )?;
        let rows = plan.sql.fetch_all(self.connection_mut()).await?;
        decode_page(rows, number, size, |row| {
            Ok((
                fields.read(row)?,
                annotations.decode(row, &mut plan.aliases.iter())?,
            ))
        })
    }
}
