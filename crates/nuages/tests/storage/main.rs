//! Exercise only the public storage API from an application crate.
mod account_identity;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod admin;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod admin_relation;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod assets;
#[cfg(feature = "files")]
mod attachments;
mod audit_scope;
#[cfg(unix)]
mod backfill_process;
#[cfg(feature = "cache")]
mod cache;
mod comparisons;
#[cfg(feature = "sqlite")]
mod contracts;
mod deadlines;
#[cfg(feature = "sqlite")]
mod defaults;
mod drafts;
#[cfg(feature = "dto")]
mod dto;
mod expr_update;
#[cfg(feature = "sqlite")]
mod field_access;
mod forms;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod hidden_controls;
#[cfg(feature = "sqlite")]
mod http_contract;
#[cfg(all(feature = "sqlite", feature = "i18n"))]
mod i18n;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod inline;
#[path = "../support/isolated.rs"]
mod isolated;
#[cfg(feature = "sqlite")]
mod json_contracts;
#[cfg(all(feature = "sqlite", feature = "html"))]
mod list_edit;
mod listing;
mod login;
mod nested;
mod nested_reads;
mod organization_routes;
#[cfg(target_os = "linux")]
mod peer_cost;
mod query_flow;
mod relations;
mod reports;
#[cfg(feature = "sqlite")]
mod resource_reads;
#[cfg(feature = "images")]
mod restore;
#[cfg(feature = "sqlite")]
mod routes;
mod scoped;
mod seek;
#[cfg(feature = "sqlite")]
mod signup_profile;
mod snapshot;
#[cfg(feature = "mfa")]
mod staff_mfa;
mod tag_app;
mod tasks;
mod through;
mod tokens;
#[cfg(all(feature = "sqlite", feature = "images"))]
mod uuid_service;
#[cfg(feature = "sqlite")]
mod webhook;

// Drive each top-level scenario on the same runtime. Awaiting them all
// from one large async function adds its unoptimized poll frame to every
// nested call, overflowing the default Linux test stack in long suites.
fn scenario_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}
