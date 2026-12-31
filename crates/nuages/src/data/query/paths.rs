//! Typed paths never read or retain a model instance. Only following a field
//! instantiates another selector set, even across cycles and self-references.
//! Bare comparisons keep their full path until SQL compilation, when one
//! filter can bind multiple predicates to the same related row.
use super::{
    Column, Compare, Entity, Expr, Field, Filter, Key, ManyToMany, Marker, Model, Ordered, Ref,
    Relation, Restriction, Scalar, Scope, Store, UuidKey, UuidRef, change, relations, restriction,
    subqueries::Link,
};
use crate::{
    Result,
    data::{HasColumns, OneTarget, OneToOne},
};
use std::{any::TypeId, marker::PhantomData, ops::Deref, sync::Arc};

mod editor;
pub(super) mod filters;
mod postgres;
pub(crate) use editor::LabelPath;
mod joins;
pub(in crate::data) use joins::ScalarJoins;
mod order;
pub(super) use order::{Aliases, JoinAliases, PathOrder};

/// The SQL scalar type after following a nullable reference. A column
/// which is already nullable retains its single Option layer.
#[doc(hidden)]
pub trait OptionalValue: Store {
    type Optional: Store;
}

/// One directed foreign key, including the owner when two fields have the
/// same target. A through collection has a reverse and then a forward edge.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct Edge {
    pub(crate) model: TypeId,
    pub(crate) table: &'static str,
    pub(crate) via: &'static Field,
    pub(crate) forward: bool,
    single: bool,
    // Two different collections may start at the same through-table FK.
    declaration: usize,
    pub(crate) validate: fn(&'static Field) -> Result<()>,
    pub(crate) read: fn(&'static Field) -> Result<()>,
    pub(in crate::data) restriction: fn(Option<Scope>) -> Result<Restriction>,
}

impl Edge {
    fn new<Owner: Model, Target: Model, R: Relation<Target> + Store + 'static>(
        via: Column<Owner, R>,
        forward: bool,
    ) -> Self {
        let validate = |field| {
            relations::reference::<Owner, Target>(Column::<Owner, R>::__new(field)).map(drop)
        };
        if forward {
            Self::to::<Target>(via.field(), forward, validate)
        } else {
            Self::to::<Owner>(via.field(), forward, validate)
        }
    }

    fn to<M: Model>(
        via: &'static Field,
        forward: bool,
        validate: fn(&'static Field) -> Result<()>,
    ) -> Self {
        Self {
            model: TypeId::of::<M>(),
            table: M::TABLE,
            via,
            forward,
            single: forward || relations::unique_reference::<M>(via),
            declaration: 0,
            validate,
            read: change::readable::<M>,
            restriction: restriction::<M>,
        }
    }

    fn wrap(self, child: Arc<Expr>, count: Option<CountComparison>) -> Arc<Expr> {
        Arc::new(Expr::Related {
            model: self.model,
            table: self.table,
            link: Link::path(self, count),
            restriction: self.restriction,
            predicate: child,
        })
    }
}

mod sealed {
    pub trait Path {}
}

/// A path retains its root and current model. A field index, not just its
/// target model, identifies each step. No path implies lazy loading.
pub trait Path: sealed::Path + 'static {
    type Root: Model;
    type Target: Model;

    #[doc(hidden)]
    fn edges(out: &mut Vec<Edge>);
}

fn wrap<P: Path>(child: Filter<P::Target>) -> Filter<P::Root> {
    let mut edges = Vec::new();
    P::edges(&mut edges);
    if edges.is_empty() {
        Filter(child.0, PhantomData)
    } else {
        Filter::new(Expr::Path {
            edges,
            test: child.0,
        })
    }
}

#[doc(hidden)]
pub struct Root<M>(Marker<M>);
impl<M> sealed::Path for Root<M> {}
impl<M: Model> Path for Root<M> {
    type Root = M;
    type Target = M;
    fn edges(_: &mut Vec<Edge>) {}
}

// Keeping the exact Rust type as an input to Slot avoids publishing a
// private application type as an associated type on a public model.
#[doc(hidden)]
pub trait Slot<T, const I: usize>: Model {
    const COLUMN: Column<Self, T>;
    fn reference_value(&self) -> T;
}

#[doc(hidden)]
pub trait Reference: Store + Relation<Self::Target> + 'static {
    type Target: Model;
}
macro_rules! reference {
    ($t:ty) => {
        impl<M: Model> Reference for $t {
            type Target = M;
        }
    };
}
reference!(Ref<M>);
reference!(UuidRef<M>);
reference!(Option<Ref<M>>);
reference!(Option<UuidRef<M>>);
reference!(OneToOne<M>);
reference!(Option<OneToOne<M>>);

/// A local reference or a field reached through one or more relationships.
pub struct FieldPath<P: Path, T, const I: usize>(Column<P::Target, T>, Marker<P>);
impl<P: Path, T, const I: usize> Copy for FieldPath<P, T, I> {}
impl<P: Path, T, const I: usize> Clone for FieldPath<P, T, I> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<P: Path, T, const I: usize> FieldPath<P, T, I> {
    #[doc(hidden)]
    pub const fn __new(column: Column<P::Target, T>) -> Self {
        Self(column, PhantomData)
    }

    #[doc(hidden)]
    pub fn column(self) -> Column<P::Target, T> {
        self.0
    }
}
impl<P: Path, T, const I: usize> sealed::Path for FieldPath<P, T, I> {}
impl<P: Path, R: Reference, const I: usize> Path for FieldPath<P, R, I>
where
    P::Target: Slot<R, I>,
{
    type Root = P::Root;
    type Target = R::Target;
    fn edges(out: &mut Vec<Edge>) {
        P::edges(out);
        out.push(Edge::new::<_, R::Target, _>(P::Target::COLUMN, true));
    }
}
impl<P: Path, R: Reference, const I: usize> Deref for FieldPath<P, R, I>
where
    P::Target: Slot<R, I>,
    R::Target: HasColumns,
{
    type Target = <R::Target as HasColumns>::PathColumns<Self>;
    fn deref(&self) -> &Self::Target {
        R::Target::path_columns::<Self>()
    }
}

impl<P: Path, T: Store, const I: usize> FieldPath<P, T, I> {
    pub fn eq(self, value: impl super::QueryLiteral<T>) -> Filter<P::Root> {
        wrap::<P>(self.0.eq(value))
    }
    pub fn ne(self, value: impl super::QueryLiteral<T>) -> Filter<P::Root> {
        wrap::<P>(self.0.ne(value))
    }
    pub fn is_in(
        self,
        values: impl IntoIterator<Item = impl super::QueryLiteral<T>>,
    ) -> Filter<P::Root> {
        wrap::<P>(
            self.0
                .is_in(values.into_iter().map(super::QueryLiteral::into_literal)),
        )
    }
}
// A required leaf can still be absent after an optional hop. This also
// includes a path through a collection with no matching row.
#[doc(hidden)]
pub trait Nullable<T>: Path {}
impl<M: Model, T> Nullable<Option<T>> for Root<M> {}
impl<P: Path, M: Model, T, const I: usize> Nullable<T> for Collection<P, M, I> where Self: Path {}
impl<P: Path, M: Model, T, const I: usize> Nullable<T> for Inverse<P, M, I> where Self: Path {}
macro_rules! nullable_path {
    ($reference:ident) => {
        impl<P: Nullable<T>, M: Model, T, const I: usize> Nullable<T>
            for FieldPath<P, $reference<M>, I>
        where
            Self: Path,
        {
        }
        impl<P: Path, M: Model, T, const I: usize> Nullable<T>
            for FieldPath<P, Option<$reference<M>>, I>
        where
            Self: Path,
        {
        }
    };
}
nullable_path!(Ref);
nullable_path!(UuidRef);
nullable_path!(OneToOne);

impl<P: Nullable<T>, T, const I: usize> FieldPath<P, T, I> {
    /// Match either an absent relationship or a NULL terminal field.
    pub fn is_null(self) -> Filter<P::Root> {
        wrap::<P>(Filter::new(Expr::Eq(self.0.field(), Scalar::Null)))
    }
    /// Require the complete path to exist and the field to be non-NULL.
    pub fn is_not_null(self) -> Filter<P::Root> {
        wrap::<P>(!Filter::new(Expr::Eq(self.0.field(), Scalar::Null)))
    }
}
macro_rules! belongs_to {
    ($reference:ident, $id:ident) => {
        impl<P: Path, M: Entity, const I: usize> FieldPath<P, $reference<M>, I> {
            pub fn belongs_to(self, key: $id<M>) -> Filter<P::Root> {
                wrap::<P>(self.0.belongs_to(key))
            }
        }
        impl<P: Path, M: Entity, const I: usize> FieldPath<P, Option<$reference<M>>, I> {
            pub fn belongs_to(self, key: $id<M>) -> Filter<P::Root> {
                wrap::<P>(self.0.eq(Some($reference::new(key))))
            }
        }
    };
}
belongs_to!(Ref, Key);
belongs_to!(UuidRef, UuidKey);

impl<P: Path, M: OneTarget, const I: usize> FieldPath<P, OneToOne<M>, I> {
    pub fn belongs_to(self, key: M::Primary) -> Filter<P::Root> {
        wrap::<P>(self.0.belongs_to(key))
    }
}
impl<P: Path, M: OneTarget, const I: usize> FieldPath<P, Option<OneToOne<M>>, I> {
    pub fn belongs_to(self, key: M::Primary) -> Filter<P::Root> {
        wrap::<P>(self.0.eq(OneToOne::new(key)))
    }
}

macro_rules! ordered {
    ($($name:ident),+) => {
        impl<P: Path, T: Ordered, const I: usize> FieldPath<P, T, I> {
            $(pub fn $name(self, value: impl super::QueryLiteral<T::Bound>) -> Filter<P::Root> {
                wrap::<P>(self.0.$name(value))
            })+
            pub fn between(self, lower: impl super::QueryLiteral<T::Bound>, upper: impl super::QueryLiteral<T::Bound>) -> Filter<P::Root> {
                wrap::<P>(self.0.between(lower, upper))
            }
        }
    };
}
ordered!(lt, lte, gt, gte);

macro_rules! text_search {
    ($t:ty) => {
        impl<P: Path, const I: usize> FieldPath<P, $t, I> {
            pub fn contains(self, value: &str) -> Filter<P::Root> {
                wrap::<P>(self.0.contains(value))
            }
            pub fn starts_with(self, prefix: &str) -> Filter<P::Root> {
                wrap::<P>(self.0.starts_with(prefix))
            }
            pub fn ends_with(self, suffix: &str) -> Filter<P::Root> {
                wrap::<P>(self.0.ends_with(suffix))
            }
            pub fn icontains(self, value: &str) -> Filter<P::Root> {
                wrap::<P>(self.0.icontains(value))
            }
        }
    };
}
text_search!(String);
text_search!(Option<String>);

impl<P: Path, const I: usize> From<FieldPath<P, bool, I>> for Filter<P::Root> {
    fn from(flag: FieldPath<P, bool, I>) -> Self {
        flag.eq(true)
    }
}
impl<P: Path, const I: usize> std::ops::Not for FieldPath<P, bool, I> {
    type Output = Filter<P::Root>;
    fn not(self) -> Self::Output {
        !self.eq(true)
    }
}
impl<P: Path, const I: usize, F: Into<Filter<P::Root>>> std::ops::BitAnd<F>
    for FieldPath<P, bool, I>
{
    type Output = Filter<P::Root>;
    fn bitand(self, rhs: F) -> Self::Output {
        self.eq(true) & rhs
    }
}
impl<P: Path, const I: usize, F: Into<Filter<P::Root>>> std::ops::BitOr<F>
    for FieldPath<P, bool, I>
{
    type Output = Filter<P::Root>;
    fn bitor(self, rhs: F) -> Self::Output {
        self.eq(true) | rhs
    }
}

#[doc(hidden)]
pub trait Declared<T: Model, const I: usize>: Model {
    fn source() -> impl super::load::CollectionSource<Self, T>;

    fn relation() -> CollectionLink<Self, T> {
        super::load::CollectionSource::describe(Self::source())
    }
}

/// A reverse path declared with `has_one` must never multiply its parent.
#[doc(hidden)]
pub trait Singular<T: Model, const I: usize>: Declared<T, I> {
    fn unique_ref() -> Result<&'static Field> {
        let link = Self::relation();
        let edge = link.reverse;
        (edge.validate)(edge.via)?;
        if link.through.is_some() || !edge.single {
            return Err(crate::Error::Invalid("has_one requires a unique reference"));
        }
        Ok(edge.via)
    }
}

#[doc(hidden)]
pub struct CollectionLink<M: Model, T: Model> {
    reverse: Edge,
    through: Option<Edge>,
    endpoints: Marker<(M, T)>,
}
impl<M: Model, T: Model> CollectionLink<M, T> {
    pub fn reverse(via: Column<T, impl Relation<M> + Store + 'static>) -> Self {
        Self {
            reverse: Edge::new::<_, M, _>(via, false),
            through: None,
            endpoints: PhantomData,
        }
    }
    pub fn through<L: Model>(relation: ManyToMany<M, L, T>) -> Self {
        Self {
            reverse: Edge::new::<_, M, _>(relation.from, false),
            through: Some(Edge::new::<_, T, _>(relation.to, true)),
            endpoints: PhantomData,
        }
    }

    fn filter(self, child: Filter<T>, count: Option<(Compare, i64)>) -> Filter<M> {
        let predicate = match self.through {
            Some(edge) => edge.wrap(child.0, None),
            None => child.0,
        };
        let count = count.map(|(op, value)| CountComparison {
            op,
            value,
            distinct: self.through.map(|edge| edge.via),
        });
        Filter(self.reverse.wrap(predicate, count), PhantomData)
    }
}

/// One reverse or many-to-many declaration. Within one filter, comparisons
/// on the same path bind one child. Separate filters or explicit `any` calls
/// can match different children.
pub struct Collection<P, T, const I: usize, const ONE: bool = false>(Marker<(P, T)>);
pub type Inverse<P, T, const I: usize> = Collection<P, T, I, true>;
impl<P, T, const I: usize, const ONE: bool> Copy for Collection<P, T, I, ONE> {}
impl<P, T, const I: usize, const ONE: bool> Clone for Collection<P, T, I, ONE> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<P, T, const I: usize, const ONE: bool> Collection<P, T, I, ONE> {
    #[doc(hidden)]
    pub const fn __new() -> Self {
        Self(PhantomData)
    }
}
impl<P, T, const I: usize, const ONE: bool> sealed::Path for Collection<P, T, I, ONE> {}
impl<P: Path, T: Model, const I: usize, const ONE: bool> Path for Collection<P, T, I, ONE>
where
    P::Target: Declared<T, I>,
{
    type Root = P::Root;
    type Target = T;
    fn edges(out: &mut Vec<Edge>) {
        P::edges(out);
        let link = P::Target::relation();
        out.push(Edge {
            declaration: I,
            ..link.reverse
        });
        out.extend(link.through);
    }
}
impl<P: Path, T: HasColumns, const I: usize, const ONE: bool> Deref for Collection<P, T, I, ONE>
where
    P::Target: Declared<T, I>,
{
    type Target = T::PathColumns<Self>;
    fn deref(&self) -> &Self::Target {
        T::path_columns::<Self>()
    }
}

impl<P: Path, T: Model, const I: usize> Inverse<P, T, I>
where
    P::Target: Singular<T, I>,
{
    pub fn is_not_null(self) -> Filter<P::Root> {
        wrap::<P>(P::Target::relation().filter(Filter::all(), None))
    }

    pub fn is_null(self) -> Filter<P::Root> {
        !self.is_not_null()
    }
}
impl<P: Path, T: HasColumns, const I: usize> Collection<P, T, I>
where
    P::Target: Declared<T, I>,
{
    pub fn any<F: Into<Filter<T>>>(
        self,
        condition: impl FnOnce(&T::Filters) -> F,
    ) -> Filter<P::Root> {
        wrap::<P>(P::Target::relation().filter(condition(T::filter_columns()).into(), None))
    }
    pub fn none<F: Into<Filter<T>>>(
        self,
        condition: impl FnOnce(&T::Filters) -> F,
    ) -> Filter<P::Root> {
        wrap::<P>(!P::Target::relation().filter(condition(T::filter_columns()).into(), None))
    }
    pub fn exists(self) -> Filter<P::Root> {
        self.any(|_| Filter::all())
    }
    pub fn is_empty(self) -> Filter<P::Root> {
        self.none(|_| Filter::all())
    }
    /// Count target identities, even when several link rows lead to one target.
    pub fn count(self) -> Count<P, T, I> {
        Count(self)
    }
}

#[derive(Clone, Copy)]
pub(super) struct CountComparison {
    pub op: Compare,
    pub value: i64,
    pub distinct: Option<&'static Field>,
}

/// A correlated collection size for predicates and annotations.
pub struct Count<P, T, const I: usize>(Collection<P, T, I>);
impl<P, T, const I: usize> Copy for Count<P, T, I> {}
impl<P, T, const I: usize> Clone for Count<P, T, I> {
    fn clone(&self) -> Self {
        *self
    }
}
macro_rules! compare_count {
    ($($name:ident => $op:ident),+) => {
        impl<P: Path, T: Model, const I: usize> Count<P, T, I>
        where P::Target: Declared<T, I>,
        {
            $(pub fn $name(self, value: i64) -> Filter<P::Root> {
                wrap::<P>(P::Target::relation().filter(Filter::all(), Some((Compare::$op, value))))
            })+
        }
    };
}
compare_count!(eq => Eq, ne => Ne, lt => Lt, lte => Lte, gt => Gt, gte => Gte);
