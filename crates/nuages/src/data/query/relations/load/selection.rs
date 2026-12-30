//! Fold a path back toward its root, replacing only the requested slots.
//! The same prefix has exactly one slot, even across tuples and chained
//! calls. Prefetch wins over a join in either order.
use super::{Layout, LoadModel, Missing};
use crate::data::{
    Model,
    paths::{Collection, FieldPath, Path, Reference, Root},
};
use std::marker::PhantomData;

pub struct Auto;
pub struct Batch;
pub struct One<R, Mode, S>(PhantomData<fn() -> (R, Mode, S)>);
pub struct Many<T, S>(PhantomData<fn() -> (T, S)>);

pub trait Combine<Mode> {
    type Strategy;
}
impl Combine<Auto> for Auto {
    type Strategy = Auto;
}
impl Combine<Batch> for Auto {
    type Strategy = Batch;
}
impl<Mode> Combine<Mode> for Batch {
    type Strategy = Batch;
}

// Numbering is local to a model. Field and collection indices can overlap.
pub struct Forward<const I: usize>;
pub struct Reverse<const I: usize>;
pub trait Place<Key> {
    type Current;
    type Replace<Slot>;
}

pub struct End;
pub trait Add<Shape> {
    type Result;
}
impl<S> Add<S> for End {
    type Result = S;
}

pub struct Step<Key, Kind, Rest>(PhantomData<fn() -> (Key, Kind, Rest)>);
impl<Key, Kind, Rest, S> Add<S> for Step<Key, Kind, Rest>
where
    S: Place<Key>,
    Kind: Merge<S::Current, Rest>,
{
    type Result = S::Replace<Kind::Result>;
}

pub trait Merge<Old, Rest> {
    type Result;
}

impl<R: Reference, Mode, Rest> Merge<Missing, Rest> for One<R, Mode, ()>
where
    R::Target: LoadModel,
    Rest: Add<<R::Target as LoadModel>::Empty>,
{
    type Result = One<R, Mode, Rest::Result>;
}
impl<R, OldMode: Combine<Mode>, Mode, S, Rest: Add<S>> Merge<One<R, OldMode, S>, Rest>
    for One<R, Mode, ()>
{
    type Result = One<R, OldMode::Strategy, Rest::Result>;
}
impl<T: LoadModel, Rest: Add<T::Empty>> Merge<Missing, Rest> for Many<T, ()> {
    type Result = Many<T, Rest::Result>;
}
impl<T, S, Rest: Add<S>> Merge<Many<T, S>, Rest> for Many<T, ()> {
    type Result = Many<T, Rest::Result>;
}

pub trait Route<Mode, Rest> {
    type Changes;
}
impl<M, Mode, Rest> Route<Mode, Rest> for Root<M> {
    type Changes = Rest;
}
impl<P: Path, R: Reference, Mode, Rest, const I: usize> Route<Mode, Rest> for FieldPath<P, R, I>
where
    P: Route<Auto, Step<Forward<I>, One<R, Mode, ()>, Rest>>,
{
    type Changes = P::Changes;
}
impl<P, T, Mode, Rest, const I: usize> Route<Mode, Rest> for Collection<P, T, I>
where
    P: Route<Auto, Step<Reverse<I>, Many<T, ()>, Rest>>,
{
    type Changes = P::Changes;
}

#[diagnostic::on_unimplemented(
    message = "select a relation on `{M}` or a tuple of relations",
    note = "select scalar columns with values or a named projection"
)]
pub trait Request<M: Model, S, Mode> {
    type Output: Layout<M>;
}
impl<P, M: Model, S, Mode> Request<M, S, Mode> for P
where
    P: Path<Root = M> + Route<Mode, End>,
    P::Changes: Add<S>,
    <P::Changes as Add<S>>::Result: Layout<M>,
{
    type Output = <P::Changes as Add<S>>::Result;
}

impl<M: Model, S, Mode, P: Request<M, S, Mode>> Request<M, S, Mode> for (P,) {
    type Output = P::Output;
}
macro_rules! tuple {
    ($head:ident, $($rest:ident),+) => {
        impl<M: Model, S, Mode, $head: Request<M, S, Mode>, $($rest),+> Request<M, S, Mode>
            for ($head, $($rest,)+)
        where
            ($($rest,)+): Request<M, $head::Output, Mode>,
        {
            type Output = <($($rest,)+) as Request<M, $head::Output, Mode>>::Output;
        }
    };
}
tuple!(A, B);
tuple!(A, B, C);
tuple!(A, B, C, D);
tuple!(A, B, C, D, E);
tuple!(A, B, C, D, E, F);
tuple!(A, B, C, D, E, F, G);
tuple!(A, B, C, D, E, F, G, H);
