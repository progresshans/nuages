//! A validated single FK path for an independent staff editor. The editor
//! wraps the original model for policy dispatch. Keep both table identity and
//! the original typed path when applying a predicate or ordering to that row.
use super::{FieldPath, Path, relations, wrap};
use crate::{
    Error, Result,
    data::{
        Entity, Field, Filter, Kind, Model, Order, Ordered, Projected,
        query::{Expr, SortDirection},
    },
};
use std::{marker::PhantomData, sync::Arc};

type Bind = fn(&'static Field, &str, bool) -> Result<Arc<Expr>>;

pub(crate) struct LabelPath {
    table: &'static str,
    pub via: &'static Field,
    pub label: &'static Field,
    order: Order<()>,
    bind: Bind,
}

impl LabelPath {
    pub(crate) fn new<P: Path, T: Ordered<Bound = String> + 'static, const I: usize>(
        path: FieldPath<P, T, I>,
    ) -> Result<Self>
    where
        FieldPath<P, T, I>: Projected<P::Root>,
    {
        let mut edges = Vec::new();
        P::edges(&mut edges);
        let [edge] = edges.as_slice() else {
            return Err(Error::Invalid("expected one foreign key"));
        };
        if !edge.forward
            || P::Target::SCOPE.is_some()
            || edge.via.from_actor
            || !edge.via.related.is_empty()
        {
            return Err(Error::Invalid("expected an unscoped to-one reference"));
        }
        (edge.validate)(edge.via)?;
        let label = relations::selected(path.column())?;
        if label.kind != Kind::Text
            || !P::Target::ADMIN_FIELDS
                .iter()
                .any(|f| f.name == label.name && f.readable)
        {
            return Err(Error::Forbidden);
        }
        Ok(Self {
            table: P::Root::TABLE,
            via: edge.via,
            label,
            order: path.asc().erased(),
            bind: |field, value, exact| {
                let test = if exact {
                    Filter::<P::Target>::exact_text(field, value)?
                } else {
                    Filter::<P::Target>::contains(field, value)?
                };
                Ok(wrap::<P>(test).0)
            },
        })
    }

    fn check<M: Model>(&self) -> Result<()> {
        let via = M::field(self.via.name)?;
        if M::TABLE != self.table
            || via.column != self.via.column
            || via.target != self.via.target
            || via.kind != self.via.kind
        {
            return Err(Error::Invalid("editor relationship"));
        }
        Ok(())
    }

    pub(crate) fn search<M: Model>(&self, value: &str, exact: bool) -> Result<Filter<M>> {
        self.check::<M>()?;
        Ok(Filter((self.bind)(self.label, value, exact)?, PhantomData))
    }

    pub(crate) fn order<M: Model>(&self, descending: bool) -> Result<Order<M>> {
        self.check::<M>()?;
        let direction = if descending {
            SortDirection::DESC
        } else {
            SortDirection::ASC
        };
        Ok(Order(self.label, direction, PhantomData, self.order.3))
    }
}
