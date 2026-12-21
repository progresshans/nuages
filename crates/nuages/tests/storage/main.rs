//! Exercise only the public storage API from an application crate.
#[cfg(feature = "sqlite")]
mod routes;
mod scoped;
mod tag_app;
#[cfg(all(feature = "sqlite", feature = "images"))]
mod uuid_service;
