//! Query configuration stays on this branch's immutable plan. A node can
//! exist solely to address a descendant. No rows, connections or authorization
//! decisions are cached here.
use super::selection::{End, Pick};
use crate::{
    Error, Result,
    data::{
        BatchResult, BoundedRows, Bounds, Filter, Model, QuerySet, Selected,
        paths::{
            Collection, Declared, FieldPath, Inverse, Path, Reference, Singular, Slot as FieldSlot,
        },
        query::Expr,
    },
};
use std::{
    any::{Any, TypeId},
    collections::BTreeMap,
    marker::PhantomData,
    sync::Arc,
};

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Key {
    Field(usize),
    Collection(usize),
}

#[derive(Clone, Default)]
#[doc(hidden)]
pub struct Plan {
    children: BTreeMap<Key, Arc<Plan>>,
    source: Option<Arc<dyn Any + Send + Sync>>,
    conflict: bool,
}

impl Plan {
    pub(super) fn push(&mut self, key: Key) -> &mut Self {
        Arc::make_mut(self.children.entry(key).or_default())
    }

    pub(super) fn set<T: Model>(&mut self, child: ChildQuery<T>) {
        if let Some(existing) = &self.source {
            if !existing
                .downcast_ref::<ChildQuery<T>>()
                .is_some_and(|old| old.same(&child))
            {
                self.conflict = true;
            }
        } else {
            self.source = Some(Arc::new(child));
        }
    }
}

pub(super) fn child<M: Model, T: Model>(parent: &QuerySet<M>, key: Key) -> Result<ChildQuery<T>> {
    let branch = parent
        .source
        .loads
        .as_ref()
        .and_then(|p| p.children.get(&key));
    if branch.is_some_and(|p| p.conflict) {
        return Err(Error::Invalid("conflicting relation queries"));
    }
    let mut child = match branch.and_then(|p| p.source.as_ref()) {
        Some(source) => {
            let source = source
                .downcast_ref::<ChildQuery<T>>()
                .ok_or(Error::Invalid("relation query model"))?;
            ChildQuery {
                query: source.query.clone(),
                bounds: source.bounds,
                projection: source.projection,
            }
        }
        None => T::query().into(),
    };
    child.query.source.loads = branch.cloned();
    Ok(child)
}

#[doc(hidden)]
pub struct ChildQuery<T: Model> {
    pub(super) query: QuerySet<T>,
    pub(super) bounds: Bounds,
    projection: Option<TypeId>,
}

// Compare the data actually captured by local predicates. Never compare
// generated SQL or discard the other arm of a boolean expression: even
// a constant-false branch can contain a protected field or relationship.
fn same_predicate(left: &Arc<Expr>, right: &Arc<Expr>) -> bool {
    if Arc::ptr_eq(left, right) {
        return true;
    }
    match (left.as_ref(), right.as_ref()) {
        (Expr::Constant(a), Expr::Constant(b)) => a == b,
        (Expr::Eq(a, x), Expr::Eq(b, y)) => a == b && x == y,
        (Expr::In(a, x), Expr::In(b, y)) => a == b && x == y,
        (Expr::Pg(a, p, x), Expr::Pg(b, q, y)) => a == b && p == q && x == y,
        (Expr::Contains(a, x), Expr::Contains(b, y))
        | (Expr::IContains(a, x), Expr::IContains(b, y)) => a == b && x == y,
        (Expr::Compare(a, op, x), Expr::Compare(b, other, y)) => a == b && op == other && x == y,
        (Expr::And(a, x), Expr::And(b, y)) | (Expr::Or(a, x), Expr::Or(b, y)) => {
            same_predicate(a, b) && same_predicate(x, y)
        }
        (Expr::Not(a), Expr::Not(b)) | (Expr::Exclude(a), Expr::Exclude(b)) => same_predicate(a, b),
        // Computed expressions and related subqueries can own additional
        // validation callbacks. Reuse only the same shared node for these.
        _ => false,
    }
}

fn same_filters<T>(a: &[Filter<T>], b: &[Filter<T>]) -> bool {
    fn terms<M>(filters: &[Filter<M>]) -> impl Iterator<Item = &Arc<Expr>> {
        filters
            .iter()
            .map(|filter| &filter.0)
            .filter(|expr| !matches!(expr.as_ref(), Expr::Constant(true)))
    }
    let mut rhs = terms(b);
    terms(a).all(|term| rhs.next().is_some_and(|other| same_predicate(term, other)))
        && rhs.next().is_none()
}

impl<T: Model> ChildQuery<T> {
    fn same(&self, other: &Self) -> bool {
        let (a, b) = (&self.query.source, &other.query.source);
        self.projection == other.projection
            && self.bounds.limit == other.bounds.limit
            && self.bounds.offset.unwrap_or_default() == other.bounds.offset.unwrap_or_default()
            && a.organization == b.organization
            && same_predicate(&a.scope.0, &b.scope.0)
            && same_filters(&a.filters, &b.filters)
            && a.order.len() == b.order.len()
            && a.order.iter().zip(&b.order).all(|(a, b)| {
                a.field() == b.field()
                    && a.path_id() == b.path_id()
                    && a.direction().descending == b.direction().descending
                    && a.direction().nulls_first == b.direction().nulls_first
            })
    }
}

impl<T: Model> From<QuerySet<T>> for ChildQuery<T> {
    fn from(query: QuerySet<T>) -> Self {
        Self {
            query,
            bounds: Bounds::default(),
            projection: None,
        }
    }
}
/// A child query belongs to exactly one relationship. Plain model rows
/// and a reusable child result share the same filtering and paging plan.
pub struct Configured<P: Path, Tail> {
    pub(super) child: ChildQuery<P::Target>,
    marker: PhantomData<fn() -> (P, Tail)>,
}

#[doc(hidden)]
pub trait Target<T: Model> {
    type Tail;
    fn child_query(self) -> ChildQuery<T>;
}
#[doc(hidden)]
pub trait Single<T: Model>: Target<T> {}

impl<T: Model> Target<T> for QuerySet<T> {
    type Tail = End;
    fn child_query(self) -> ChildQuery<T> {
        self.into()
    }
}
impl<T: Model> Single<T> for QuerySet<T> {}

impl<T: Model, V: BatchResult<T> + Sync> Target<T> for Selected<T, V> {
    type Tail = Pick<V>;
    fn child_query(self) -> ChildQuery<T> {
        ChildQuery {
            projection: Some(TypeId::of::<V>()),
            ..ChildQuery::from(self.source)
        }
    }
}
impl<T: Model, V: BatchResult<T> + Sync> Single<T> for Selected<T, V> {}

impl<T: Model, Q: Single<T>> Target<T> for BoundedRows<T, Q> {
    type Tail = Q::Tail;
    fn child_query(self) -> ChildQuery<T> {
        ChildQuery {
            bounds: self.bounds,
            ..self.query.child_query()
        }
    }
}

impl<P: Path, R: Reference, const I: usize> FieldPath<P, R, I>
where
    P::Target: FieldSlot<R, I>,
{
    /// Filter or select a single child. A configured child can be absent
    /// even when the stored foreign key was required.
    pub fn query<Q: Single<R::Target>>(self, target: Q) -> Configured<Self, Q::Tail> {
        Configured {
            child: target.child_query(),
            marker: PhantomData,
        }
    }
}

impl<P: Path, T: Model, const I: usize> Collection<P, T, I>
where
    P::Target: Declared<T, I>,
{
    /// Apply a model or named result query independently to every parent.
    /// Offset and limit use the child's deterministic order.
    pub fn query<Q: Target<T>>(self, targets: Q) -> Configured<Self, Q::Tail> {
        Configured {
            child: targets.child_query(),
            marker: PhantomData,
        }
    }
}

impl<P: Path, T: Model, const I: usize> Inverse<P, T, I>
where
    P::Target: Singular<T, I>,
{
    /// Select a filtered or named child while preserving the parent.
    pub fn query<Q: Single<T>>(self, target: Q) -> Configured<Self, Q::Tail> {
        Configured {
            child: target.child_query(),
            marker: PhantomData,
        }
    }
}
