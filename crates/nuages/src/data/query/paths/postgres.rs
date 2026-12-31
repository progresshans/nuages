//! Forward typed predicates through the same relation grouping and
//! authorization path used by scalar columns.
use super::{FieldPath, Path, wrap};
use crate::data::{Filter, PgArray, PgElement, PgEndpoint, PgRange};

macro_rules! array_path {
    ($ty:ty) => {
        impl<P: Path, T: PgElement, const I: usize> FieldPath<P, $ty, I> {
            pub fn contains(self, element: impl Into<T>) -> Filter<P::Root> {
                wrap::<P>(self.0.contains(element))
            }
            pub fn contains_all(self, other: impl Into<PgArray<T>>) -> Filter<P::Root> {
                wrap::<P>(self.0.contains_all(other))
            }
            pub fn contained_by(self, other: impl Into<PgArray<T>>) -> Filter<P::Root> {
                wrap::<P>(self.0.contained_by(other))
            }
            pub fn overlaps(self, other: impl Into<PgArray<T>>) -> Filter<P::Root> {
                wrap::<P>(self.0.overlaps(other))
            }
        }
    };
}
macro_rules! range_path {
    ($ty:ty) => {
        impl<P: Path, T: PgEndpoint, const I: usize> FieldPath<P, $ty, I> {
            pub fn contains(self, point: T) -> Filter<P::Root> {
                wrap::<P>(self.0.contains(point))
            }
            pub fn contains_range(self, other: PgRange<T>) -> Filter<P::Root> {
                wrap::<P>(self.0.contains_range(other))
            }
            pub fn contained_by(self, other: PgRange<T>) -> Filter<P::Root> {
                wrap::<P>(self.0.contained_by(other))
            }
            pub fn overlaps(self, other: PgRange<T>) -> Filter<P::Root> {
                wrap::<P>(self.0.overlaps(other))
            }
        }
    };
}
array_path!(PgArray<T>);
array_path!(Option<PgArray<T>>);
range_path!(PgRange<T>);
range_path!(Option<PgRange<T>>);
