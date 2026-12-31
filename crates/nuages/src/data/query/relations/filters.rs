//! Reuse the predicates of a typed query as an existence condition. Each
//! edge still resolves its own organization when the outer query executes.
use super::super::{Correlated, Expr, Filter, restriction, subqueries::Link};
use super::{Column, Model, QuerySet, Relation, Store, reference};
use crate::Result;
use std::any::TypeId;

impl<M: Model> QuerySet<M> {
    pub(in crate::data::query) fn condition(&self) -> Filter<M> {
        if self.source.filters.is_empty() {
            return self.source.scope.clone();
        }
        // Reusing a child query must keep the same row bindings as executing
        // it directly, including independently chained collection filters.
        Filter::new(Expr::Filters(
            std::iter::once(&self.source.scope)
                .chain(&self.source.filters)
                .map(|term| term.0.clone())
                .collect(),
        ))
    }

    /// Match a parent if any child in this query references it. Multiple
    /// matching rows count only once. The child ordering does not matter.
    pub fn related<P: Model>(
        &self,
        via: Column<M, impl Relation<P> + Store + 'static>,
    ) -> Result<Filter<P>> {
        reference::<M, P>(via)?;
        Ok(Filter::related(via, self.condition()))
    }

    /// Match rows whose forward key references a visible row of this
    /// query. A missing or filtered-out target never matches, even when
    /// the source foreign key is optional. Negation also finds missing keys.
    pub fn referenced_by<P: Model>(
        &self,
        via: Column<P, impl Relation<M> + Store + 'static>,
    ) -> Result<Filter<P>> {
        Ok(Filter::new(Expr::Related {
            model: TypeId::of::<M>(),
            table: M::TABLE,
            link: Link::reference::<M>(reference::<P, M>(via)?, true),
            restriction: restriction::<M>,
            predicate: self.condition().0,
        }))
    }

    /// Count only the children satisfying this query. Like related_measure,
    /// this is one correlated expression and does not multiply parent rows.
    pub fn related_count<P: Model>(
        &self,
        via: Column<M, impl Relation<P> + Store + 'static>,
    ) -> Result<Correlated<'_, P, M, i64>> {
        let key = Column::<M, M::Id>::__new(M::field("id")?);
        Ok(self.related_measure(via, key.count()))
    }
}
