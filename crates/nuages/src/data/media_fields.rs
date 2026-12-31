//! Virtual model fields identify attachment slots. A decoded model owns no
//! provider object key or bytes, and constructing one performs no file I/O.
use super::Model;
use std::marker::PhantomData;

#[cfg(feature = "files")]
#[doc(hidden)]
pub use crate::Attachment;
#[cfg(feature = "images")]
#[doc(hidden)]
pub use crate::ImageOptions;
#[doc(hidden)]
pub use crate::{Policy, Resource};

/// Implemented by `#[derive(Model)]` for models declaring attachment fields.
pub trait ModelMedia: Model {
    #[doc(hidden)]
    fn __install_media<Site: 'static>(resource: Resource<Self, Site>) -> Resource<Self, Site>
    where
        Self: Policy<Site>;
}

impl<M: ModelMedia + Policy<Site>, Site: 'static> Resource<M, Site> {
    /// Expose this model's declared file slots and image on this resource.
    /// Other views of the same model retain their own access rules. Mount
    /// the owner with [crate::App::mount] so deletion retires stored objects.
    pub fn model_media(self) -> Self {
        M::__install_media(self)
    }
}

macro_rules! media_field {
    ($field:ident, $reference:ident, $config:ty, $description:literal) => {
        #[doc = $description]
        pub struct $field<M: Model> {
            name: &'static str,
            configure: fn() -> $config,
            model: PhantomData<fn() -> M>,
        }

        impl<M: Model> Copy for $field<M> {}
        impl<M: Model> Clone for $field<M> {
            fn clone(&self) -> Self {
                *self
            }
        }
        impl<M: Model> $field<M> {
            #[doc(hidden)]
            pub const fn __new(name: &'static str, configure: fn() -> $config) -> Self {
                Self {
                    name,
                    configure,
                    model: PhantomData,
                }
            }

            /// The declared slot name. This is never a local or remote path.
            pub const fn name(self) -> &'static str {
                self.name
            }

            #[doc(hidden)]
            pub fn __configuration(self) -> $config {
                (self.configure)()
            }

            #[doc(hidden)]
            pub fn __bind(self, owner: M::Id) -> $reference<M> {
                $reference { field: self, owner }
            }
        }

        /// A typed owner and slot, including when no file has been uploaded.
        /// Reading this field never grants access to the contents. Use the
        /// resource's authorized upload, list and download operations.
        pub struct $reference<M: Model> {
            field: $field<M>,
            owner: M::Id,
        }

        impl<M: Model> Copy for $reference<M> {}
        impl<M: Model> Clone for $reference<M> {
            fn clone(&self) -> Self {
                *self
            }
        }
        impl<M: Model> std::fmt::Debug for $reference<M> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($reference))
                    .field("owner", &self.owner)
                    .field("field", &self.field.name)
                    .finish()
            }
        }
        impl<M: Model> $reference<M> {
            pub fn owner(self) -> M::Id {
                self.owner
            }
            pub fn field(self) -> $field<M> {
                self.field
            }
        }
    };
}

#[cfg(feature = "files")]
media_field!(
    FileField,
    File,
    Attachment<M>,
    "A model's typed document slot, declared with `#[file(...)]`."
);
#[cfg(feature = "images")]
media_field!(
    ImageField,
    Image,
    ImageOptions,
    "A model's typed display image, declared with `#[image]`."
);
