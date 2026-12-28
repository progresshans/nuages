//! A multi-organization catalog, ordering API and optional checkout and approval pages.
pub mod approval;
pub mod catalog;
mod commands;
pub mod delivery;
pub mod models;
pub mod orders;
mod routes;
pub mod spending;

use nuages::prelude::*;
use std::time::Duration;

fn accounts() -> Accounts {
    Accounts::username().signup().password_confirmation()
}

pub fn app() -> App {
    App::new("Shop")
        .accounts(accounts())
        .commands()
        .audit_scopes()
        .health_checks("/ops/", Duration::from_secs(2))
        .command_images::<models::Purchase>(ImageOptions::default())
        .module("shop.models", models::register)
        .module("shop.routes", routes::register)
        .module("shop.delivery", delivery::register)
        .module("shop.commands", commands::register)
}

/// Add the lightweight submission and progress endpoints. The ordinary
/// shop and all existing order receipts keep their original contracts.
pub fn with_order_requests() -> App {
    routes::checkout::requests(app())
}
