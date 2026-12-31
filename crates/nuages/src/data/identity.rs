//! Keys are model-specific in the public ORM. Erase the model marker only
//! where several kinds of object share one ledger or relationship scope.
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    str::FromStr,
};

use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::{Builder, Uuid};

use super::{Entity, Json, Key, Kind, Model, Ref, Row, Store, types::Scalar};
use crate::{Error, Result};

mod sealed {
    pub trait Key<M> {}
    impl<M> Key<M> for super::Key<M> {}
    impl<M> Key<M> for super::UuidKey<M> {}
}

/// A key for exactly one model. Integer and UUID keys cannot be interchanged.
///
/// ```compile_fail
/// use nuages::prelude::*;
/// #[derive(Model)]
/// #[model(name="calendar.Event",table="event")]
/// struct Event { id: UuidKey<Self> }
/// fn load(id: impl RecordKey<Event>) {}
/// load(Key::<Event>::new(1).unwrap());
/// ```
pub trait RecordKey<M: Model>:
    sealed::Key<M>
    + super::lookup::Keys<M, Shape = super::lookup::Single>
    + Store
    + Copy
    + fmt::Display
    + fmt::Debug
    + Eq
    + Hash
    + Serialize
    + FromStr<Err = Error>
    + Into<M::Id>
    + Send
    + Sync
    + 'static
{
    /// Required foreign key pointing to this key's model.
    type Reference: Relation<M> + Store + Send + Sync + 'static;
    fn reference(self) -> Self::Reference;
    fn object_id(self) -> ObjectId;
    fn from_object_id(id: ObjectId) -> Result<Self>;
}

impl<M: Model<Id = Key<M>>> RecordKey<M> for Key<M> {
    type Reference = Ref<M>;
    fn reference(self) -> Self::Reference {
        Ref::new(self)
    }
    fn object_id(self) -> ObjectId {
        self.into()
    }

    fn from_object_id(id: ObjectId) -> Result<Self> {
        match id {
            ObjectId::Integer(value) => Self::new(value.get()),
            ObjectId::Uuid(_) => Err(Error::Invalid("id")),
        }
    }
}

impl<M: Model<Id = UuidKey<M>>> RecordKey<M> for UuidKey<M> {
    type Reference = UuidRef<M>;
    fn reference(self) -> Self::Reference {
        UuidRef::new(self)
    }
    fn object_id(self) -> ObjectId {
        self.into()
    }

    fn from_object_id(id: ObjectId) -> Result<Self> {
        match id {
            ObjectId::Uuid(value) => Ok(Self(value.0, PhantomData)),
            ObjectId::Integer(_) => Err(Error::Invalid("id")),
        }
    }
}

/// A model-independent identifier. Keep its resource or table alongside it.
/// JSON uses a string for both forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectId {
    Integer(Key<()>),
    Uuid(UuidKey<()>),
}

impl ObjectId {
    pub(super) fn scalar(self) -> Scalar {
        match self {
            Self::Integer(key) => key.scalar(),
            Self::Uuid(key) => key.scalar(),
        }
    }
}

impl<M> From<Key<M>> for ObjectId {
    fn from(value: Key<M>) -> Self {
        Self::Integer(value.erase())
    }
}

impl<M> From<UuidKey<M>> for ObjectId {
    fn from(value: UuidKey<M>) -> Self {
        Self::Uuid(UuidKey(value.0, PhantomData))
    }
}

impl PartialEq<i64> for ObjectId {
    fn eq(&self, other: &i64) -> bool {
        matches!(self, Self::Integer(key) if key.get() == *other)
    }
}

impl PartialEq<ObjectId> for i64 {
    fn eq(&self, other: &ObjectId) -> bool {
        other == self
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Integer(key) => fmt::Display::fmt(key, f),
            Self::Uuid(key) => fmt::Display::fmt(key, f),
        }
    }
}

impl FromStr for ObjectId {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        if s.len() == 36 {
            s.parse().map(Self::Uuid)
        } else {
            s.parse().map(Self::Integer)
        }
    }
}

impl Serialize for ObjectId {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ObjectId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// A typed UUID. New rows receive a v4 identifier. Existing identifiers must
/// use the lowercase hyphenated spelling, regardless of their UUID version.
pub struct UuidKey<M>(Uuid, PhantomData<fn() -> M>);

impl<M> UuidKey<M> {
    pub(crate) fn typed<T>(self) -> UuidKey<T> {
        UuidKey(self.0, PhantomData)
    }
    pub(super) fn uuid(&self) -> Uuid {
        self.0
    }
    pub fn new_v4() -> Result<Self> {
        let mut bytes = [0_u8; 16];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| Error::Internal)?;
        Ok(Self(
            Builder::from_random_bytes(bytes).into_uuid(),
            PhantomData,
        ))
    }
}

impl<M> FromStr for UuidKey<M> {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        let id = Uuid::try_parse(s).map_err(|_| Error::Invalid("id"))?;
        let mut bytes = [0; 36];
        let canonical: &str = id.hyphenated().encode_lower(&mut bytes);
        if canonical != s {
            return Err(Error::Invalid("id"));
        }
        Ok(Self(id, PhantomData))
    }
}

/// A UUID foreign key. Accessing the key does not load the related row.
pub struct UuidRef<M>(UuidKey<M>);

impl<M> UuidRef<M> {
    pub const fn new(id: UuidKey<M>) -> Self {
        Self(id)
    }
    pub const fn id(self) -> UuidKey<M> {
        self.0
    }
}

impl<M> FromStr for UuidRef<M> {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        s.parse().map(Self)
    }
}

// Deriving these implementations would also require M to be Copy, Ord, etc.
macro_rules! uuid_value {
    ($ty:ident) => {
        impl<M> Copy for $ty<M> {}
        impl<M> Clone for $ty<M> {
            fn clone(&self) -> Self {
                *self
            }
        }
        impl<M> PartialEq for $ty<M> {
            fn eq(&self, other: &Self) -> bool {
                self.0 == other.0
            }
        }
        impl<M> Eq for $ty<M> {}
        impl<M> PartialOrd for $ty<M> {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }
        impl<M> Ord for $ty<M> {
            fn cmp(&self, other: &Self) -> Ordering {
                self.0.cmp(&other.0)
            }
        }
        impl<M> Hash for $ty<M> {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.0.hash(state)
            }
        }
        impl<M> fmt::Display for $ty<M> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }
        impl<M> fmt::Debug for $ty<M> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($ty), "({})"), self.0)
            }
        }
        impl<M> Serialize for $ty<M> {
            fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }
        impl<'de, M> Deserialize<'de> for $ty<M> {
            fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
                String::deserialize(d)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}
uuid_value!(UuidKey);
uuid_value!(UuidRef);

impl<M> Store for UuidKey<M> {
    const KIND: Kind = Kind::UuidKey;
    fn read(row: &Row, column: &str) -> Result<Self> {
        row.0.uuid_text(column)?.parse().map_err(|_| Error::Storage)
    }
    fn scalar(self) -> Scalar {
        Scalar::Text(self.to_string())
    }
    fn json(&self) -> Json {
        Json::String(self.to_string())
    }
}

impl<M: Entity> Store for UuidRef<M> {
    const KIND: Kind = {
        assert!(
            matches!(M::KEY_KIND, Kind::UuidKey),
            "UuidRef requires a UUID primary key"
        );
        Kind::UuidRef
    };
    const TARGET: Option<&'static str> = Some(M::TABLE);
    const TARGET_COLUMNS: &'static [&'static str] = M::COLUMNS;
    fn read(row: &Row, column: &str) -> Result<Self> {
        Ok(Self(UuidKey::read(row, column)?))
    }
    fn scalar(self) -> Scalar {
        self.id().scalar()
    }
    fn json(&self) -> Json {
        self.id().json()
    }
}

// Both account key types resolve from a freshly authenticated actor.
// Optional foreign keys cannot establish an organization membership.
pub trait AccountRef<M: Entity>: Store + Send + Sync + 'static {
    fn for_actor(actor: &crate::auth::Actor) -> Option<Self>;
}
impl<M: Entity> AccountRef<M> for Ref<M> {
    fn for_actor(actor: &crate::auth::Actor) -> Option<Self> {
        actor.key_for().map(Self::new)
    }
}
impl<M: Entity> AccountRef<M> for UuidRef<M> {
    fn for_actor(actor: &crate::auth::Actor) -> Option<Self> {
        actor.uuid_key_for().map(Self::new)
    }
}

// Only real, typed foreign keys can connect two query scopes.
pub trait Relation<M> {}
impl<M> Relation<M> for Ref<M> {}
impl<M> Relation<M> for UuidRef<M> {}
impl<M> Relation<M> for Option<Ref<M>> {}
impl<M> Relation<M> for Option<UuidRef<M>> {}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::data::Filter;
    use serde_json::json;

    // No Clone, Ord or Serialize on these models. Only the IDs need them.
    type RoomId = UuidKey<Room>;
    #[derive(Model)]
    #[model(name = "venue.Room", table = "venue_room")]
    struct Room {
        id: RoomId,
        name: String,
    }

    #[derive(Model)]
    #[model(name="venue.Seat",table="venue_seat", scope=room)]
    struct Seat {
        id: UuidKey<Self>,
        #[column(on_delete=Restrict)]
        room: UuidRef<Room>,
        price: i64,
    }

    #[derive(Model)]
    #[model(name="venue.Booking",table="venue_booking",scope=location)]
    struct Booking {
        id: Key<Self>,
        #[column(on_delete=Restrict)]
        location: UuidRef<Room>,
        #[column(on_delete=Restrict)]
        seat: Option<UuidRef<Seat>>,
    }

    #[test]
    fn keys_use_one_canonical_string_and_reject_other_key_kinds() -> Result<()> {
        let raw = "0194c0a2-741d-7fb0-a96e-27bb33e0507c";
        let id: RoomId = raw.parse()?;
        let reference = UuidRef::new(id);
        assert_eq!(id.to_string(), raw);
        assert_eq!(id.object_id().to_string(), raw);
        assert_eq!(serde_json::to_value(reference)?, json!(raw));
        assert_eq!(
            serde_json::from_value::<UuidRef<Room>>(json!(raw))?.id(),
            id
        );
        assert_eq!(raw.parse::<ObjectId>()?, id.object_id());
        assert_eq!("1".parse::<ObjectId>()?, 1);
        assert_eq!(RoomId::from_object_id(id.object_id())?, id);
        assert!(RoomId::from_object_id("1".parse()?).is_err());
        assert!(Key::<Booking>::from_object_id(id.object_id()).is_err());
        assert!(serde_json::from_value::<ObjectId>(json!(1)).is_err());
        for bad in [
            raw.to_ascii_uppercase(),
            raw.replace('-', ""),
            format!("{{{raw}}}"),
            format!("urn:uuid:{raw}"),
            "1".into(),
        ] {
            assert!(bad.parse::<RoomId>().is_err());
            assert!(Filter::<Room>::eq(Room::ID.field(), json!(bad)).is_err());
            assert!(Seat::assignment(Seat::ROOM.field(), json!(bad)).is_err());
        }
        assert!(Room::assignment(Room::ID.field(), json!(raw)).is_err());
        assert!(Filter::<Booking>::eq(Booking::ID.field(), json!(raw)).is_err());
        assert_eq!(Seat::ROOM.field().column, "room_id");
        Ok(())
    }

    use crate::data::{QuerySet, Revision};
    #[derive(Model)]
    #[model(name="venue.Pass",table="venue_pass",scope=room)]
    struct Pass {
        id: UuidKey<Self>,
        #[column(on_delete=Restrict)]
        room: UuidRef<Room>,
        #[column(on_delete=Restrict)]
        booking: Ref<Booking>,
        label: String,
        version: Revision,
    }

    pub(in crate::data) fn register(app: crate::App) -> crate::App {
        app.model::<Room>()
            .model::<Seat>()
            .model::<Booking>()
            .model::<Pass>()
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn generated_keys_round_trip_through_scopes_mixed_relations_and_batches() -> Result<()> {
        let root = tempfile::tempdir()?;
        let project = register(crate::App::new("venue")).project(root.path())?;
        project.migrations().make()?;
        project.migration_command("apply").await?;
        exercise(&project).await
    }

    pub(in crate::data) async fn exercise(project: &crate::Project) -> Result<()> {
        let app = project.start().await?;
        let mut tx = app.transaction().await?;
        let create = |name: &str| vec![Room::NAME.set(name.to_owned())];
        let a = tx.insert(create("Main")).await?.id;
        let b = tx.insert(create("Other")).await?.id;
        assert_ne!(a, b);
        assert_eq!(a.0.get_version_num(), 4);
        assert!(matches!(
            tx.insert(vec![Room::ID.set(a), Room::NAME.set("forged".into())])
                .await,
            Err(Error::Invalid(_))
        ));
        let seats = QuerySet::<Seat>::new(Filter::all());
        assert!(matches!(tx.count(&seats).await, Err(Error::Forbidden)));
        tx.scope(a)?;
        assert!(matches!(tx.scope(b), Err(Error::Forbidden)));
        assert!(matches!(
            tx.insert(vec![Seat::ROOM.set(UuidRef::new(b)), Seat::PRICE.set(1)])
                .await,
            Err(Error::Forbidden)
        ));
        // Cross both the 900-bind insert and the 300-row update boundaries.
        let rows = (0..301).map(|i| vec![Seat::PRICE.set(i)]).collect();
        assert_eq!(tx.insert_many::<Seat>(rows).await?, 301);
        let keys = tx.keys(&seats).await?;
        assert_eq!(keys.len(), 301);
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
        let changes = keys.iter().copied().map(|id| (id, 99)).collect();
        assert_eq!(tx.set_many(&seats, Seat::PRICE, changes).await?, 301);
        let locked = tx.lock_many(&seats, &[keys[300], keys[0]]).await?;
        assert_eq!(locked[0].id, keys[0]);
        assert!(locked.iter().all(|s| s.price == 99 && s.room.id() == a));
        let seat = keys[0];
        let booking = tx.insert(vec![Booking::SEAT.set(None)]).await?;
        let bookings = QuerySet::<Booking>::new(Filter::all());
        assert_eq!(tx.one(&bookings).await?.seat, None);
        let update = Booking::assignment(Booking::SEAT.field(), json!(seat))?;
        tx.update(&bookings, booking.id, None, vec![update]).await?;
        let pass = tx
            .insert(vec![
                Pass::BOOKING.set(Ref::new(booking.id)),
                Pass::LABEL.set("entry".into()),
            ])
            .await?;
        let passes = QuerySet::new(Pass::BOOKING.belongs_to(booking.id));
        let updated = tx
            .update(
                &passes,
                pass.id,
                Some(pass.version),
                vec![Pass::LABEL.set("vip".into())],
            )
            .await?;
        assert!(matches!(
            tx.delete(&passes, pass.id, Some(pass.version)).await,
            Err(Error::StaleVersion)
        ));
        tx.delete(&passes, pass.id, Some(updated.version)).await?;
        let selected = QuerySet::new(Filter::related(
            Seat::ROOM,
            Filter::related(Booking::SEAT, Filter::all()),
        ));
        assert_eq!(tx.keys(&selected).await?, [a]);
        tx.commit().await?;
        app.close().await;

        let app = project.start().await?;
        let mut tx = app.transaction().await?;
        tx.scope(b)?;
        assert!(matches!(tx.lock(&seats, seat).await, Err(Error::NotFound)));
        assert!(!tx.exists(&selected).await?);
        assert!(matches!(
            tx.insert(vec![Booking::SEAT.set(Some(UuidRef::new(seat)))])
                .await,
            Err(Error::Constraint)
        ));
        tx.rollback().await?;
        let mut tx = app.transaction().await?;
        tx.scope(a)?;
        assert_eq!(
            tx.get(&bookings, booking.id).await?.seat.unwrap().id(),
            seat
        );
        assert_eq!(
            tx.keys(&QuerySet::new(
                Seat::ROOM.belongs_to(a).and(Seat::ID.eq(seat))
            ))
            .await?,
            [seat]
        );
        tx.delete(&bookings, booking.id, None).await?;
        tx.delete(&seats, seat, None).await?;
        assert_eq!(tx.count(&seats).await?, 300);
        tx.commit().await?;
        app.close().await;
        Ok(())
    }
}
