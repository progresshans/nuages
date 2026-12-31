//! Unique mandatory or nullable references. Preserve the target's key type
//! without adding a new storage kind or changing migration history.
use super::{
    Entity, Json, Key, Kind, Model, RecordKey, Row, Store,
    identity::{AccountRef, Relation},
    types::Scalar,
};
use crate::{Error, Result, User, auth::Actor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, str::FromStr};

mod sealed {
    pub trait Target {}
    impl<M: super::Model> Target for M {}
    impl Target for super::User {}
    pub trait Account {}
}

#[doc(hidden)]
pub trait OneTarget: Entity + sealed::Target {
    type Primary: Store + Copy + Eq + fmt::Debug + Serialize + FromStr<Err = Error> + Send + Sync;
    type Reference: 'static;
    fn actor_id(actor: &Actor) -> Option<Self::Primary>;
}

impl<M: Model> OneTarget for M {
    type Primary = M::Id;
    type Reference = <M::Id as RecordKey<M>>::Reference;
    fn actor_id(actor: &Actor) -> Option<Self::Primary> {
        if actor.key_for::<M>().is_some() || actor.uuid_key_for::<M>().is_some() {
            M::Id::from_object_id(actor.public_id()).ok()
        } else {
            None
        }
    }
}

impl OneTarget for User {
    type Primary = Key<Self>;
    type Reference = super::Ref<Self>;
    fn actor_id(actor: &Actor) -> Option<Self::Primary> {
        actor.key_for()
    }
}

// Account assembly verifies the exact Rust target and optionality, not just
// the table name. Only the uniqueness marker may differ from a regular FK.
#[doc(hidden)]
pub trait AccountColumn: sealed::Account {
    type Canonical: 'static;
}
impl<T: Entity> sealed::Account for super::Ref<T> {}
impl<T: Entity> AccountColumn for super::Ref<T> {
    type Canonical = Self;
}
impl<T: Entity> sealed::Account for super::UuidRef<T> {}
impl<T: Entity> AccountColumn for super::UuidRef<T> {
    type Canonical = Self;
}
impl<T: OneTarget> sealed::Account for OneToOne<T> {}
impl<T: OneTarget> AccountColumn for OneToOne<T> {
    type Canonical = T::Reference;
}
impl<R: AccountColumn> sealed::Account for Option<R> {}
impl<R: AccountColumn> AccountColumn for Option<R> {
    type Canonical = Option<R::Canonical>;
}

/// A foreign key with a database uniqueness constraint. Use `Option<OneToOne<T>>`
/// for an optional link. On T, `has_one(profile = Profile::OWNER)` exposes a
/// reverse path whose result also allows a missing child.
pub struct OneToOne<T: OneTarget>(T::Primary);

impl<T: OneTarget> OneToOne<T> {
    pub const fn new(key: T::Primary) -> Self {
        Self(key)
    }

    pub const fn id(self) -> T::Primary {
        self.0
    }
}

impl<T: OneTarget> Copy for OneToOne<T> {}
impl<T: OneTarget> Clone for OneToOne<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: OneTarget> Eq for OneToOne<T> {}
impl<T: OneTarget> PartialEq for OneToOne<T> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl<T: OneTarget> fmt::Debug for OneToOne<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OneToOne").field(&self.0).finish()
    }
}
impl<T: OneTarget> Serialize for OneToOne<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
impl<'de, T: OneTarget> Deserialize<'de> for OneToOne<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}
impl<T: OneTarget> Store for OneToOne<T> {
    const KIND: Kind = match T::KEY_KIND {
        Kind::Key => Kind::Ref,
        Kind::UuidKey => Kind::UuidRef,
        _ => panic!("a one-to-one target needs an integer or UUID key"),
    };
    const ONE_TO_ONE: bool = true;
    const TARGET: Option<&'static str> = Some(T::TABLE);
    const TARGET_COLUMNS: &'static [&'static str] = T::COLUMNS;
    fn read(row: &Row, column: &str) -> Result<Self> {
        T::Primary::read(row, column).map(Self)
    }
    fn scalar(self) -> Scalar {
        self.0.scalar()
    }
    fn json(&self) -> Json {
        self.0.json()
    }
}
impl<T: OneTarget> Relation<T> for OneToOne<T> {}
impl<T: OneTarget> Relation<T> for Option<OneToOne<T>> {}
impl<T: OneTarget> AccountRef<T> for OneToOne<T> {
    fn for_actor(actor: &Actor) -> Option<Self> {
        T::actor_id(actor).map(Self)
    }
}

impl<M, T: OneTarget> super::Column<M, OneToOne<T>> {
    pub fn belongs_to(self, key: T::Primary) -> super::Filter<M> {
        self.eq(OneToOne::new(key))
    }
}
