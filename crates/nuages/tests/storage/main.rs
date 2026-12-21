//! Exercise only the public storage API from an application crate.
mod comparisons;
mod deadlines;
mod expr_update;
mod nested;
mod query_flow;
mod relations;
mod reports;
#[cfg(feature = "sqlite")]
mod routes;
mod scoped;
mod seek;
mod tag_app;
#[cfg(all(feature = "sqlite", feature = "images"))]
mod uuid_service;
