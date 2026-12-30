//! Query configuration stays on this branch's immutable plan. A node can
//! exist solely to address a descendant. No rows, connections or authorization
//! decisions are cached here.
use super::selection::{End, Pick};
use crate::{
    Error, Result,
    data::{
        BatchResult, BoundedRows, Bounds, Model, QuerySet, Selected,
        paths::{Collection, Declared, FieldPath, Path, Reference, Slot as FieldSlot},
    },
};
use std::{any::Any, collections::BTreeMap, marker::PhantomData, sync::Arc};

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
}

impl<T: Model> ChildQuery<T> {
    // Independently built predicates may have different captures and
    // values. Only a clone of the same scope and filters can be reused.
    fn same(&self, other: &Self) -> bool {
        let (a, b) = (&self.query.source, &other.query.source);
        self.bounds.limit == other.bounds.limit
            && self.bounds.offset == other.bounds.offset
            && a.organization == b.organization
            && Arc::ptr_eq(&a.scope.0, &b.scope.0)
            && a.filters.len() == b.filters.len()
            && a.filters
                .iter()
                .zip(&b.filters)
                .all(|(a, b)| Arc::ptr_eq(&a.0, &b.0))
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
        self.source.into()
    }
}
impl<T: Model, V: BatchResult<T> + Sync> Single<T> for Selected<T, V> {}

impl<T: Model, Q: Single<T>> Target<T> for BoundedRows<T, Q> {
    type Tail = Q::Tail;
    fn child_query(self) -> ChildQuery<T> {
        ChildQuery {
            query: self.query.child_query().query,
            bounds: self.bounds,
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
