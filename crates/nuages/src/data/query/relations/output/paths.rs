//! Only the storage values terminal can attach a transaction's direct
//! read authority to a projection. A regular column keeps its own codec.
use super::{Outputs, Projected, Projection, Slot, sealed, selected};
use crate::{
    Error, Result,
    app::ModelAccess,
    data::{
        Date, Decimal, Entity, JsonDocument, Key, LocalTime, Model, OneTarget, OneToOne, QuerySet,
        Ref, Revision, Row, Store, Transaction, UtcDateTime, UuidKey, UuidRef,
        paths::{
            FieldPath, Inverse, OptionalValue, Path, Root, ScalarJoins, Singular, Slot as PathSlot,
        },
    },
};
use std::{any::TypeId, slice::Iter, sync::Arc};

pub(crate) struct StorageValues<'a, S> {
    columns: &'a S,
    access: Arc<ModelAccess>,
}

impl<M: Model> QuerySet<M> {
    pub(crate) fn storage_values<'a, S: Projected<M>>(
        &'a self,
        columns: &'a S,
        tx: &Transaction,
    ) -> Projection<'a, M, StorageValues<'a, S>> {
        self.project(StorageValues {
            columns,
            access: tx.storage.clone(),
        })
    }
}

impl<S> sealed::Columns for StorageValues<'_, S> {}
impl<M: Model, S: Projected<M>> Projected<M> for StorageValues<'_, S> {
    type Output = S::Output;

    fn write(&self, out: &mut Outputs) -> Result<()> {
        out.joins = Some(ScalarJoins::new(self.access.clone()));
        self.columns.write(out)
    }

    fn decode(row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output> {
        S::decode(row, aliases)
    }
}

// A SQL scalar has a single NULL state. If a path traverses several
// optional FKs or selects a nullable leaf, wrap it in Option only once.
macro_rules! nullable {
    ($($ty:ty),+) => {
        $(impl OptionalValue for $ty { type Optional = Option<Self>; })+
    }
}
nullable!(
    String,
    i16,
    i32,
    u16,
    u32,
    i64,
    bool,
    Date,
    LocalTime,
    UtcDateTime,
    JsonDocument,
    Revision
);
impl<const P: u8, const S: u8> OptionalValue for Decimal<P, S> {
    type Optional = Option<Self>;
}
impl<T: crate::data::PgElement> OptionalValue for crate::PgArray<T> {
    type Optional = Option<Self>;
}
impl<T: crate::data::PgEndpoint> OptionalValue for crate::PgRange<T> {
    type Optional = Option<Self>;
}
impl<T: Store> OptionalValue for Option<T> {
    type Optional = Self;
}
macro_rules! nullable_key {
    ($($name:ident),+) => {
        $(impl<T: Entity> OptionalValue for $name<T> { type Optional = Option<Self>; })+
    }
}
nullable_key!(Key, UuidKey, Ref, UuidRef);
impl<T: OneTarget> OptionalValue for OneToOne<T> {
    type Optional = Option<Self>;
}

// A collection has no Forward implementation. Its leaf cannot quietly
// turn one parent into several result rows.
pub trait Forward<T: Store>: Path {
    type Value: Store + Send + 'static;
}
impl<M: Model, T: Store + Send + 'static> Forward<T> for Root<M> {
    type Value = T;
}
macro_rules! forward {
    ($reference:ident) => {
        impl<T: Store, P: Forward<T>, M: Model, const I: usize> Forward<T>
            for FieldPath<P, $reference<M>, I>
        where
            P::Target: PathSlot<$reference<M>, I>,
        {
            type Value = P::Value;
        }
        impl<T: OptionalValue, P: Forward<T::Optional>, M: Model, const I: usize> Forward<T>
            for FieldPath<P, Option<$reference<M>>, I>
        where
            P::Target: PathSlot<Option<$reference<M>>, I>,
        {
            type Value = P::Value;
        }
    };
}
forward!(Ref);
forward!(UuidRef);
forward!(OneToOne);

// A parent is valid before its unique child is created, even if every
// field on the child is required.
impl<T: OptionalValue, P: Forward<T::Optional>, M: Model, const I: usize> Forward<T>
    for Inverse<P, M, I>
where
    P::Target: Singular<M, I>,
{
    type Value = P::Value;
}

impl<P: Path, T, const I: usize> sealed::Columns for FieldPath<P, T, I> {}
impl<M: Model, T: Store + Send + 'static, P: Forward<T, Root = M>, const I: usize> Projected<M>
    for FieldPath<P, T, I>
{
    type Output = P::Value;

    fn write(&self, out: &mut Outputs) -> Result<()> {
        let column = self.column();
        let mut path = Vec::new();
        P::edges(&mut path);
        if path.is_empty() {
            return column.write(out);
        }
        let field = selected(column)?;
        let joins = out
            .joins
            .as_mut()
            .ok_or(Error::Invalid("select related values with values()"))?;
        let alias = joins.resolve(&path)?;
        out.start();
        out.sql.push(field.expression(out.dialect, alias));
        out.end(
            None,
            Slot {
                column: None,
                related: Some((TypeId::of::<P>(), field)),
                nullable: Self::Output::NULLABLE,
                kind: field.kind,
            },
        );
        Ok(())
    }

    fn decode(row: &Row, aliases: &mut Iter<'_, String>) -> Result<Self::Output> {
        let name = aliases.next().ok_or(Error::Internal)?;
        if !Self::Output::NULLABLE && row.0.is_null(name.as_str())? {
            return Err(Error::NotFound);
        }
        Self::Output::read(row, name)
    }
}
