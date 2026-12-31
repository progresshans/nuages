//! Fold a path back toward its root, replacing only the requested slots.
//! The same prefix has exactly one slot, even across tuples and chained
//! calls. Prefetch wins over a join in either order.
use super::{
    Layout, LoadModel, Missing,
    input::View,
    plan::{Configured, Key, Plan},
};
use crate::data::{
    Model,
    paths::{Collection, FieldPath, Inverse, Path, Reference, Root, Singular},
};
use std::{marker::PhantomData, sync::Arc};

pub struct Auto;
pub struct Batch;
pub struct Original;
pub struct Filtered;
pub struct One<R, Mode, S, Policy>(PhantomData<fn() -> (R, Mode, S, Policy)>);
pub struct Many<T, S>(PhantomData<fn() -> (T, S)>);
pub struct Unique<T, Mode, S>(PhantomData<fn() -> (T, Mode, S)>);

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

impl Combine<Original> for Original {
    type Strategy = Original;
}
impl Combine<Filtered> for Original {
    type Strategy = Filtered;
}
impl<Policy> Combine<Policy> for Filtered {
    type Strategy = Filtered;
}

// Numbering is local to a model. Field and collection indices can overlap.
pub struct Forward<const I: usize>;
pub struct Reverse<const I: usize>;
pub trait Place<Key> {
    type Current;
    type Replace<Slot>;
}

pub struct End;
pub trait Empty {}
pub struct Pick<V>(PhantomData<fn() -> V>);
pub trait Add<Shape> {
    type Result;
}
impl<S> Add<S> for End {
    type Result = S;
}
// A named result owns its nested shape. Do not discard a path already
// selected below it, or mix two unrelated results for the same slot.
impl<S: Empty, V> Add<S> for Pick<V> {
    type Result = View<V>;
}
impl<V> Add<View<V>> for Pick<V> {
    type Result = View<V>;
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

impl<R: Reference, Mode, Rest, Policy> Merge<Missing, Rest> for One<R, Mode, (), Policy>
where
    R::Target: LoadModel,
    Rest: Add<<R::Target as LoadModel>::Empty>,
{
    type Result = One<R, Mode, Rest::Result, Policy>;
}
impl<R, OldMode: Combine<Mode>, Mode, S, Rest: Add<S>, OldPolicy: Combine<Policy>, Policy>
    Merge<One<R, OldMode, S, OldPolicy>, Rest> for One<R, Mode, (), Policy>
{
    type Result = One<R, OldMode::Strategy, Rest::Result, OldPolicy::Strategy>;
}
impl<T: LoadModel, Rest: Add<T::Empty>> Merge<Missing, Rest> for Many<T, ()> {
    type Result = Many<T, Rest::Result>;
}
impl<T, S, Rest: Add<S>> Merge<Many<T, S>, Rest> for Many<T, ()> {
    type Result = Many<T, Rest::Result>;
}
impl<T: LoadModel, Mode, Rest: Add<T::Empty>> Merge<Missing, Rest> for Unique<T, Mode, ()> {
    type Result = Unique<T, Mode, Rest::Result>;
}
impl<T, Old: Combine<Mode>, Mode, S, Rest: Add<S>> Merge<Unique<T, Old, S>, Rest>
    for Unique<T, Mode, ()>
{
    type Result = Unique<T, Old::Strategy, Rest::Result>;
}

pub trait Route<Mode, Rest> {
    type Changes;
}
impl<M, Mode, Rest> Route<Mode, Rest> for Root<M> {
    type Changes = Rest;
}
impl<P: Path, R: Reference, Mode, Policy, Rest, const I: usize> Route<(Mode, Policy), Rest>
    for FieldPath<P, R, I>
where
    P: Route<(Auto, Original), Step<Forward<I>, One<R, Mode, (), Policy>, Rest>>,
{
    type Changes = P::Changes;
}
impl<P, T, Mode, Rest, const I: usize> Route<Mode, Rest> for Collection<P, T, I>
where
    P: Route<(Auto, Original), Step<Reverse<I>, Many<T, ()>, Rest>>,
{
    type Changes = P::Changes;
}

impl<P: Path, T: Model, Mode, Policy, Rest, const I: usize> Route<(Mode, Policy), Rest>
    for Inverse<P, T, I>
where
    P::Target: Singular<T, I>,
    P: Route<(Auto, Original), Step<Reverse<I>, Unique<T, Mode, ()>, Rest>>,
{
    type Changes = P::Changes;
}

// Apply the very same slot indices used for the output type to the
// optional runtime settings. Only configured paths allocate plan nodes.
trait Destination {
    fn leaf(plan: &mut Plan) -> &mut Plan;
}
impl<V> Destination for Pick<V> {
    fn leaf(plan: &mut Plan) -> &mut Plan {
        plan
    }
}
impl Destination for End {
    fn leaf(plan: &mut Plan) -> &mut Plan {
        plan
    }
}
impl<const I: usize, Kind, Rest: Destination> Destination for Step<Forward<I>, Kind, Rest> {
    fn leaf(plan: &mut Plan) -> &mut Plan {
        Rest::leaf(plan.push(Key::Field(I)))
    }
}
impl<const I: usize, Kind, Rest: Destination> Destination for Step<Reverse<I>, Kind, Rest> {
    fn leaf(plan: &mut Plan) -> &mut Plan {
        Rest::leaf(plan.push(Key::Collection(I)))
    }
}

#[diagnostic::on_unimplemented(
    message = "select a relation on `{M}` or a tuple of relations",
    note = "select scalar columns with values or a named projection"
)]
pub trait Request<M: Model, S, Mode> {
    type Output: Layout<M>;
    #[doc(hidden)]
    fn register(self, plans: &mut Option<Arc<Plan>>);
}
impl<P, M: Model, S, Mode> Request<M, S, Mode> for P
where
    P: Path<Root = M> + Route<(Mode, Original), End>,
    P::Changes: Add<S>,
    <P::Changes as Add<S>>::Result: Layout<M>,
{
    type Output = <P::Changes as Add<S>>::Result;

    fn register(self, _: &mut Option<Arc<Plan>>) {}
}
impl<P, M: Model, S, Mode, Tail> Request<M, S, Mode> for Configured<P, Tail>
where
    P: Path<Root = M> + Route<(Mode, Filtered), Tail>,
    P::Changes: Add<S> + Destination,
    <P::Changes as Add<S>>::Result: Layout<M>,
{
    type Output = <P::Changes as Add<S>>::Result;
    fn register(self, plans: &mut Option<Arc<Plan>>) {
        let root = Arc::make_mut(plans.get_or_insert_with(Arc::default));
        P::Changes::leaf(root).set(self.child)
    }
}

impl<M: Model, S, Mode, P: Request<M, S, Mode>> Request<M, S, Mode> for (P,) {
    type Output = P::Output;
    fn register(self, plans: &mut Option<Arc<Plan>>) {
        self.0.register(plans)
    }
}
macro_rules! tuple {
    ($head:ident, $($rest:ident),+) => {
        impl<M: Model, S, Mode, $head: Request<M, S, Mode>, $($rest),+> Request<M, S, Mode>
            for ($head, $($rest,)+)
        where
            ($($rest,)+): Request<M, $head::Output, Mode>,
        {
            type Output = <($($rest,)+) as Request<M, $head::Output, Mode>>::Output;
            #[allow(non_snake_case)]
            fn register(self, plans: &mut Option<Arc<Plan>>) {
                let ($head, $($rest,)+) = self;
                $head.register(plans);
                <($($rest,)+) as Request<M, $head::Output, Mode>>::register(($($rest,)+), plans);
            }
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
