//! Each implicit join table goes through ordinary model registration and
//! migration planning, including the offline Migrations builder.
use super::{Migrations, Model};
use crate::{Result, app::Registry};

pub struct LinkModel {
    pub(crate) register: fn(&mut Registry) -> Result<()>,
    pub(super) migrate: fn(Migrations) -> Migrations,
}

impl LinkModel {
    pub const fn of<P: Model, L: Model, T: Model>() -> Self {
        Self {
            register: Registry::auto_link::<P, L, T>,
            migrate: Migrations::model_only::<L>,
        }
    }
}

// Keep generated UUID references compatible with the target's physical
// representation even when its primary key follows another field.
pub const fn native_id<M: Model>() -> bool {
    let mut i = 0;
    while i < M::FIELDS.len() {
        if M::FIELDS[i].kind.is_key() {
            return M::FIELDS[i].native;
        }
        i += 1;
    }
    false
}
