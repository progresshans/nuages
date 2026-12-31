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
pub type Rows<M, K, V> = <<K as Keys<M>>::Shape as Shape>::Output<V, Vec<Option<V>>>;
pub type Locked<M, K> = <<K as Keys<M>>::Shape as Shape>::Output<M, Vec<M>>;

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

/// Choose the output type before awaiting a reader. Keeping both awaits
/// on the concrete receiver avoids higher-ranked callback bounds on a
/// request or an exclusive transaction borrow.
pub enum Request<'a, K, T, B, R> {
    One(K, fn(T) -> R),
    Many(&'a [K], fn(B) -> R),
}

pub trait Shape {
    type Input<'a, M: Model>;
    type Output<T, B>;

    fn request<M: Model, T, B>(
        keys: Self::Input<'_, M>,
    ) -> Request<'_, M::Id, T, B, Self::Output<T, B>>;
}

impl Shape for Single {
    type Input<'a, M: Model> = M::Id;
    type Output<T, B> = T;

    fn request<M: Model, T, B>(
        id: Self::Input<'_, M>,
    ) -> Request<'_, M::Id, T, B, Self::Output<T, B>> {
        Request::One(id, std::convert::identity)
    }
}

impl Shape for Batch {
    type Input<'a, M: Model> = &'a [M::Id];
    type Output<T, B> = B;

    fn request<M: Model, T, B>(
        ids: Self::Input<'_, M>,
    ) -> Request<'_, M::Id, T, B, Self::Output<T, B>> {
        Request::Many(ids, std::convert::identity)
    }
}

macro_rules! read {
    ($source:ident, $keys:ident, $model:ty, $row:ty) => {{
        use $crate::data::lookup::{Request, Shape};
        match K::Shape::request::<$model, $row, Vec<Option<$row>>>($keys.input()) {
            Request::One(id, finish) => Ok(finish($source.get_one(id).await?)),
            Request::Many(ids, finish) => Ok(finish($source.get_many(ids).await?)),
        }
    }};
}
pub(crate) use read;

// Only storage projections have different bounds for a single row and a
// positional batch. Keep a single key available on every named result.
pub trait Project<M: Model, V: FromQuery<M>>: Shape {
    fn project(
        input: Self::Input<'_, M>,
        source: &Selected<M, V>,
    ) -> impl Future<Output = Result<Self::Output<V, Vec<Option<V>>>>> + Send;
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
