//! Ordering a scalar path must preserve parent rows. Reuse a loaded
//! target only when it has the same visibility as the plain relationship.
use super::{Edge, FieldPath, Path, Root};
use crate::{
    Error, Result,
    data::{
        Column, Field, Model, Order, Projected, Store,
        query::{Dialect, Scope, SortDirection, Sql, check_sortable, ident, relations::selected},
    },
};
use std::{any::TypeId, collections::HashSet, marker::PhantomData};

pub(in crate::data::query) trait Aliases: Sync {
    fn lookup(&self, parent: usize, edge: Edge) -> Option<usize>;
}

#[derive(Default)]
pub(in crate::data::query) struct JoinAliases(Vec<(usize, usize, TypeId, &'static Field, bool)>);

impl JoinAliases {
    pub(in crate::data::query) fn add<T: Model>(
        &mut self,
        parent: usize,
        level: usize,
        via: &'static Field,
        forward: bool,
    ) {
        self.0
            .push((parent, level, TypeId::of::<T>(), via, forward));
    }

    pub(in crate::data::query) fn extend(&mut self, child: Self) {
        self.0.extend(child.0);
    }
}

impl Aliases for JoinAliases {
    fn lookup(&self, parent: usize, edge: Edge) -> Option<usize> {
        self.0
            .iter()
            .find_map(|&(source, level, model, via, forward)| {
                (source == parent
                    && model == edge.model
                    && via == edge.via
                    && forward == edge.forward)
                    .then_some(level)
            })
    }
}

#[derive(Clone, Copy)]
pub(in crate::data::query) struct PathOrder {
    pub(in crate::data::query) id: TypeId,
    edges: fn(&mut Vec<Edge>),
    validate: fn(&'static Field) -> Result<()>,
}

impl<P: Path, T: Store + 'static, const I: usize> FieldPath<P, T, I>
where
    Self: Projected<P::Root>,
{
    pub fn asc(self) -> Order<P::Root> {
        self.order(SortDirection::ASC)
    }

    pub fn desc(self) -> Order<P::Root> {
        self.order(SortDirection::DESC)
    }

    fn order(self, direction: SortDirection) -> Order<P::Root> {
        let id = TypeId::of::<P>();
        let path = (id != TypeId::of::<Root<P::Root>>()).then_some(PathOrder {
            id,
            edges: P::edges,
            validate: |field| selected(Column::<P::Target, T>::__new(field)).map(drop),
        });
        super::super::Order(self.column().field(), direction, PhantomData, path)
    }
}

impl PathOrder {
    fn checked(self, field: &'static Field) -> Result<Vec<Edge>> {
        (self.validate)(field)?;
        let mut edges = vec![];
        (self.edges)(&mut edges);
        for edge in &edges {
            if !edge.single {
                return Err(Error::Invalid("ordering requires a to-one relationship"));
            }
            (edge.validate)(edge.via)?;
        }
        Ok(edges)
    }

    pub(in crate::data::query) fn allowed(
        self,
        field: &'static Field,
        direct: &HashSet<TypeId>,
    ) -> bool {
        self.checked(field)
            .is_ok_and(|edges| edges.iter().all(|edge| direct.contains(&edge.model)))
    }

    pub(in crate::data::query) fn write(
        self,
        sql: &mut Sql,
        dialect: Dialect,
        level: usize,
        organization: Option<Scope>,
        field: &'static Field,
        aliases: Option<&dyn Aliases>,
    ) -> Result<()> {
        let path = self.checked(field)?;
        check_sortable(field)?;
        let mut parent = level;
        let mut rest = path.as_slice();
        while let Some((edge, suffix)) = rest.split_first()
            && let Some(child) = aliases.and_then(|map| map.lookup(parent, *edge))
        {
            parent = child;
            rest = suffix;
        }
        let Some((first, suffix)) = rest.split_first() else {
            sql.push(format!("q{parent}.{}", ident(field.column)));
            return Ok(());
        };

        // This parent has no matching join in the caller's SELECT. A
        // scalar FK lookup returns SQL NULL on a missing target, keeping
        // the parent and its page slot. The subquery uses local aliases.
        let root = parent + 1;
        let last = root + suffix.len();
        sql.push(format!(
            "(SELECT q{last}.{} FROM {} AS q{root}",
            ident(field.column),
            ident(first.table),
        ));
        for (index, edge) in suffix.iter().enumerate() {
            let source = root + index;
            edge.left_join(sql, dialect, organization, source, source + 1)?;
        }
        sql.push(" WHERE ");
        first.link(sql, dialect, organization, parent, root)?;
        sql.push(")");
        Ok(())
    }
}
