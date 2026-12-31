//! Type-directed primary-key lookups. The key chooses the terminal before it
//! runs. Batches borrow their keys and reuse the existing positional reader.
use super::{FlatProjection, FromQuery, Key, Model, Selected, UuidKey};
use crate::Result;

mod sealed {
    pub trait Input {}
    impl<M> Input for super::Key<M> {}
    impl<M> Input for super::UuidKey<M> {}
    impl<K> Input for &[K] {}
    impl<K> Input for Vec<K> {}
    impl<K> Input for &Vec<K> {}
    impl<K, const N: usize> Input for [K; N] {}
    impl<K, const N: usize> Input for &[K; N] {}
}

/// An integer or UUID key of this model, or an ordered list of those keys.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a key or list of keys for `{M}`",
    note = "use a typed model key, a slice, a vector or an array of keys"
)]
pub trait Keys<M: Model>: sealed::Input + Send {
    type Shape: Shape;
    fn input(&self) -> <Self::Shape as Shape>::Input<'_, M>;
}

/// The key shape is known even in a generic function taking `M::Id`.
pub type Rows<M, K, V> = <<K as Keys<M>>::Shape as Shape>::Rows<V>;

pub struct Single;
pub struct Batch;

impl<M: Model<Id = Key<M>>> Keys<M> for Key<M> {
    type Shape = Single;
    fn input(&self) -> M::Id {
        *self
    }
}

impl<M: Model<Id = UuidKey<M>>> Keys<M> for UuidKey<M> {
    type Shape = Single;
    fn input(&self) -> M::Id {
        *self
    }
}

macro_rules! batch {
    ($($ty:ty),+) => {$(
        impl<M: Model> Keys<M> for $ty {
            type Shape = Batch;
            fn input(&self) -> &[M::Id] { self }
        }
    )+};
}
batch!(&[M::Id], Vec<M::Id>, &Vec<M::Id>);

impl<M: Model, const N: usize> Keys<M> for [M::Id; N] {
    type Shape = Batch;
    fn input(&self) -> &[M::Id] {
        self
    }
}

impl<M: Model, const N: usize> Keys<M> for &[M::Id; N] {
    type Shape = Batch;
    fn input(&self) -> &[M::Id] {
        *self
    }
}

/// Pass the receiver to exactly one selected operation. This also works for
/// an exclusive transaction borrow and never acquires another connection.
pub trait Shape {
    type Input<'a, M: Model>;
    type Rows<T>;

    fn read<'a, M: Model, Q, T, One, Many>(
        input: Self::Input<'a, M>,
        source: Q,
        one: impl FnOnce(Q, M::Id) -> One,
        many: impl FnOnce(Q, &'a [M::Id]) -> Many,
    ) -> impl Future<Output = Result<Self::Rows<T>>> + Send
    where
        One: Future<Output = Result<T>> + Send,
        Many: Future<Output = Result<Vec<Option<T>>>> + Send;
}

impl Shape for Single {
    type Input<'a, M: Model> = M::Id;
    type Rows<T> = T;

    fn read<'a, M: Model, Q, T, One, Many>(
        id: Self::Input<'a, M>,
        source: Q,
        one: impl FnOnce(Q, M::Id) -> One,
        _: impl FnOnce(Q, &'a [M::Id]) -> Many,
    ) -> impl Future<Output = Result<Self::Rows<T>>> + Send
    where
        One: Future<Output = Result<T>> + Send,
        Many: Future<Output = Result<Vec<Option<T>>>> + Send,
    {
        one(source, id)
    }
}

impl Shape for Batch {
    type Input<'a, M: Model> = &'a [M::Id];
    type Rows<T> = Vec<Option<T>>;

    fn read<'a, M: Model, Q, T, One, Many>(
        ids: Self::Input<'a, M>,
        source: Q,
        _: impl FnOnce(Q, M::Id) -> One,
        many: impl FnOnce(Q, &'a [M::Id]) -> Many,
    ) -> impl Future<Output = Result<Self::Rows<T>>> + Send
    where
        One: Future<Output = Result<T>> + Send,
        Many: Future<Output = Result<Vec<Option<T>>>> + Send,
    {
        many(source, ids)
    }
}

// Only storage projections have different bounds for a single row and a
// positional batch. Keep a single key available on every named result.
pub trait Project<M: Model, V: FromQuery<M>>: Shape {
    fn project(
        input: Self::Input<'_, M>,
        source: &Selected<M, V>,
    ) -> impl Future<Output = Result<Self::Rows<V>>> + Send;
}

impl<M: Model, V: FromQuery<M>> Project<M, V> for Single {
    async fn project(input: Self::Input<'_, M>, source: &Selected<M, V>) -> Result<V> {
        source.get_one(input).await
    }
}

impl<M: Model, V: FromQuery<M> + FlatProjection<M>> Project<M, V> for Batch {
    async fn project(input: Self::Input<'_, M>, source: &Selected<M, V>) -> Result<Vec<Option<V>>> {
        source.get_many(input).await
    }
}
