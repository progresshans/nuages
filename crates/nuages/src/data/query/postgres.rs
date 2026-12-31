//! Keep the left operand native. Every right operand, including a single
//! element, is bound through SQLx and cast to the declared PostgreSQL type.
use super::{Column, Dialect, Expr, Field, Filter, Kind, Scalar, Sql, Store, bind};
use crate::{
    Error, Result,
    data::{PgArray, PgElement, PgEndpoint, PgRange},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Contains,
    HasPoint,
    ContainedBy,
    Overlaps,
}

macro_rules! arrays {
    ($array:ty) => {
        impl<M, T: PgElement> Column<M, $array> {
            /// Test membership. A NULL array does not match.
            pub fn contains(self, element: impl Into<T>) -> Filter<M> {
                self.contains_all([element.into()])
            }
            /// All requested members must occur. Multiplicity is ignored.
            pub fn contains_all(self, other: impl Into<PgArray<T>>) -> Filter<M> {
                Filter::new(Expr::Pg(self.0, Operation::Contains, other.into().scalar()))
            }
            pub fn contained_by(self, other: impl Into<PgArray<T>>) -> Filter<M> {
                Filter::new(Expr::Pg(
                    self.0,
                    Operation::ContainedBy,
                    other.into().scalar(),
                ))
            }
            pub fn overlaps(self, other: impl Into<PgArray<T>>) -> Filter<M> {
                Filter::new(Expr::Pg(self.0, Operation::Overlaps, other.into().scalar()))
            }
        }
    };
}

macro_rules! ranges {
    ($range:ty) => {
        impl<M, T: PgEndpoint> Column<M, $range> {
            /// True for a point in the lower-inclusive, upper-exclusive span.
            pub fn contains(self, point: T) -> Filter<M> {
                Filter::new(Expr::Pg(
                    self.0,
                    Operation::HasPoint,
                    Scalar::Text(point.to_string()),
                ))
            }
            pub fn contains_range(self, other: PgRange<T>) -> Filter<M> {
                Filter::new(Expr::Pg(self.0, Operation::Contains, other.scalar()))
            }
            pub fn contained_by(self, other: PgRange<T>) -> Filter<M> {
                Filter::new(Expr::Pg(self.0, Operation::ContainedBy, other.scalar()))
            }
            pub fn overlaps(self, other: PgRange<T>) -> Filter<M> {
                Filter::new(Expr::Pg(self.0, Operation::Overlaps, other.scalar()))
            }
        }
    };
}
arrays!(PgArray<T>);
arrays!(Option<PgArray<T>>);
ranges!(PgRange<T>);
ranges!(Option<PgRange<T>>);

pub(super) fn render(
    sql: &mut Sql,
    dialect: Dialect,
    column: &str,
    field: &Field,
    op: Operation,
    value: &Scalar,
) -> Result<()> {
    let Kind::Pg(pg) = field.kind else {
        return Err(Error::Invalid("PostgreSQL column"));
    };
    if !field.native || dialect != Dialect::Postgres {
        return Err(Error::Schema(
            crate::data::postgres::REQUIRES_POSTGRES.into(),
        ));
    }
    sql.push(column).push(match op {
        Operation::Contains | Operation::HasPoint => " @> ",
        Operation::ContainedBy => " <@ ",
        Operation::Overlaps => " && ",
    });
    if op == Operation::HasPoint {
        let Scalar::Text(point) = value else {
            return Err(Error::Invalid("range endpoint"));
        };
        if !pg.range() {
            return Err(Error::Invalid("range column"));
        }
        sql.push("CAST(")
            .push_bind(point.as_str())
            .push(" AS ")
            .push(pg.endpoint())
            .push(")");
        Ok(())
    } else {
        bind(sql, dialect, field, value)
    }
}
