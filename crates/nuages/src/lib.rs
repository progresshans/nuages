//! Nuages — model-driven web applications in Rust.
#![forbid(unsafe_code)]

#[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
compile_error!("Select a Nuages database feature: sqlite, postgres, or mysql.");
// The derive macros use this same absolute path in the library, its
// binaries and rustdoc's separate test crates.
extern crate self as nuages;
mod db;
mod deadline;
pub use data::{Binary, Email, IpAddr, Slug, TimeDelta, UnicodeSlug, Url, Uuid, WideDecimal};
pub use data::{Deferred, FetchMode, QuerySet, atomic};
pub use data::{FileChoices, FilePath};
pub use data::{PgArray, PgRange};
pub use deadline::Deadline;
pub mod error;
pub use data::{
    Backfill, BackfillPlan, BackfillProgress, BackfillResume, BackfillStatus, BackfillStep, Date,
    Decimal, JsonDocument, JsonPatch, JsonPath, LocalTime, ObjectId, RecordKey, Rounding,
    UtcDateTime, UuidKey, UuidRef,
};
pub use error::{Error, FieldError, Result};

pub mod auth;
pub use auth::SessionKey;
#[cfg(feature = "cache")]
mod cache;
mod effects;
mod forms;
#[cfg(feature = "i18n")]
mod i18n;
mod input;
pub mod mail;
pub mod tasks;
#[cfg(feature = "cache")]
pub use cache::{Cache, CacheKey};
pub use db::{Database, LockMode};
pub use effects::{AuditEntry, AuditScope, Jobs, Notification};
pub use forms::{Form, FormRow, FormSet, Input, ModelForm, ModelInputs, Values};
#[cfg(feature = "i18n")]
pub use i18n::{Locale, Localizer, TranslationStatus};
pub use route::{FormView, JsonInput, Webhook, WebhookRequest};
mod app;
#[cfg(feature = "files")]
mod attachments;
#[cfg(feature = "files")]
pub use attachments::{AttachedFile, Attachment, AttachmentRef, AttachmentStream, FileStorage};
#[cfg(any(feature = "files", feature = "images"))]
pub use data::media_fields::ModelMedia;
#[cfg(feature = "files")]
pub use data::media_fields::{File, FileField};
#[cfg(feature = "images")]
pub use data::media_fields::{Image, ImageField};
#[cfg(feature = "html")]
mod assets;
mod client;
mod commands;
pub use commands::AppModule;
pub mod data;
#[cfg(feature = "dto")]
pub mod dto;
mod operations;
pub use app::RequestSnapshot;
pub use operations::{ActivitySnapshot, Metrics, Snapshot};
mod resource;
mod route;
mod service;
mod spec;
pub use nuages_derive::RouteParams;
#[doc(hidden)]
pub use route::RouteKey;
pub use route::{HeaderParam, NamedRoute, QueryParam, Route, RouteParams};
#[cfg(feature = "images")]
pub use service::StagedImage;
pub use service::{Command, Retry, Retry as TransactionRetry, retry_atomic};
pub use tasks::Retry as TaskRetry;
mod web;

#[cfg(feature = "sqlite")]
pub use app::TestApp;
pub use app::{AccessPlan, App, Application, Check, GrantRename, Project};
pub use client::{Client, TestResponse, TestUser};
pub use resource::{
    Action, Admin, Editorial, FieldAccess, FieldMask, FieldOptions, ListView, Objects, PageRequest,
    Permission, Policy, ReadRange, ReadScope, RelatedCount, Resource, ResourceHandle,
    ResourceQuery, RowAccess, Saved, Schema, WriteView,
};
pub use resource::{
    AdminAction, AdminFields, AdminRegistration, AdminResult, AdminSelection, AdminSite,
    ChildWrites, DisplayInputs, RelationView,
};
pub use web::{
    AccountDisplay, Context, Middleware, PageLinks, RequestInfo, Response, ResponseHeaders,
};
pub mod prelude {
    pub use crate::auth::{Accounts, Actor, PasswordProfile, SessionKey};
    pub use crate::data::CompositeModel;
    pub use crate::data::OneToOne;
    pub use crate::data::{
        Annotations, FromQuery, Lookup, ModelField, QueryView, Selected, projection,
    };
    pub use crate::data::{AppMigration, MigrationGraph, MigrationId, MigrationNode, OnConflict};
    pub use crate::data::{
        Assignment, Average, Backfill, BackfillPlan, BackfillProgress, BackfillResume,
        BackfillStatus, BackfillStep, Change, Column, ColumnChange, Compare, CursorKey, CursorPage,
        Entity, Field, Filter, HasColumns, Key, Kind, MigrationChange, MigrationPreview,
        Migrations, Model, ObjectId, Order, Page, PlanNode, QueryPlan, Ranked, Ranking, ReadSchema,
        RecordKey, Ref, Revision, Rows, SqlPreview, Transaction, Upgrade, UuidKey, UuidRef,
        ValueExpr, WindowRow, schema,
    };
    pub use crate::data::{
        DataMigration, DataStep, Historical, HistoricalField, HistoricalRow, HistoricalValue,
    };
    pub use crate::data::{Deferred, FetchMode, QueryScope, QuerySet, queryset};
    pub use crate::{
        Action, Admin, App, Application, AuditScope, Command, Context, Database, Date, Deadline,
        Decimal, FieldAccess, FieldMask, JsonDocument, JsonPatch, JsonPath, ListView, LocalTime,
        LockMode, Middleware, PageLinks, PageRequest, Permission, Policy, QueryParam, ReadScope,
        RequestInfo, Resource, ResourceHandle, Response, ResponseHeaders, Retry, Rounding, Route,
        RowAccess, User, UtcDateTime,
    };
    pub use crate::{
        AdminAction, AdminResult, AdminSelection, AdminSite, AppModule, Check, HeaderParam,
        NamedRoute, RouteParams,
    };
    #[cfg(feature = "files")]
    pub use crate::{
        AttachedFile, Attachment, AttachmentRef, AttachmentStream, File, FileField, FileStorage,
    };
    pub use crate::{Binary, Email, IpAddr, Slug, TimeDelta, UnicodeSlug, Url, Uuid, WideDecimal};
    #[cfg(feature = "cache")]
    pub use crate::{Cache, CacheKey};
    pub use crate::{ChildWrites, RelationView, TaskRetry, TransactionRetry};
    pub use crate::{
        Error, FieldError, FieldOptions, Form, FormRow, FormSet, FormView, Input, Result, Saved,
        Schema, Values, WriteView,
    };
    pub use crate::{FileChoices, FilePath};
    #[cfg(feature = "images")]
    pub use crate::{Image, ImageField, ImageOptions, StagedImage};
    #[cfg(feature = "i18n")]
    pub use crate::{Locale, Localizer};
    pub use crate::{PgArray, PgRange};
    pub use crate::{Webhook, WebhookRequest};
    pub use crate::{atomic, db_aggregate, db_function, retry_atomic};
}

/// The default account relation. Credential fields are never projectable.
pub struct User;
impl data::Entity for User {
    const TABLE: &'static str = "nuages_user";
    const COLUMNS: &'static [&'static str] = &["id", "username"];
}

#[cfg(feature = "images")]
mod media;
#[cfg(any(feature = "images", feature = "files"))]
mod objects;
#[cfg(feature = "html")]
mod ui;
#[cfg(feature = "images")]
pub use media::ImageOptions;
