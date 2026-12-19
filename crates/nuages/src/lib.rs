//! Nuages — model-driven web applications in Rust.
#![forbid(unsafe_code)]

#[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
compile_error!("Select a Nuages database feature: sqlite, postgres, or mysql.");
mod db;
pub mod error;
pub use error::{Error, FieldError, Result};

pub mod auth;
mod effects;
mod input;
pub use db::Database;
pub use effects::{AuditEntry, Jobs, Notification};
mod app;
mod client;
mod commands;
pub mod data;
mod resource;
mod spec;
mod web;

pub use app::{App, Application, Project};
pub use client::{Client, TestResponse};
pub use resource::{Action, Admin, FieldAccess, ListView, Objects, Policy, Resource};
pub use web::{Context, Response};
pub mod prelude {
    #[cfg(feature = "images")]
    pub use crate::ImageOptions;
    pub use crate::auth::{Accounts, Actor};
    pub use crate::data::{
        Assignment, Change, Column, Entity, Field, Filter, Key, Kind, Migrations, Model, Order,
        Page, Query, ReadSchema, Ref, Revision, Transaction, schema,
    };
    pub use crate::{
        Action, Admin, App, Application, Context, Database, FieldAccess, ListView, Policy,
        Resource, Response, User,
    };
    pub use crate::{Error, FieldError, Result};
}

/// The default account relation. Credential fields are never projectable.
pub struct User;
impl data::Entity for User {
    const TABLE: &'static str = "nuages_user";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
}

#[cfg(feature = "images")]
mod media;
#[cfg(feature = "html")]
mod ui;
#[cfg(feature = "images")]
pub use media::ImageOptions;
