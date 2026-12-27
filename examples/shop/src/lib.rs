//! A multi-organization catalog, ordering API and optional checkout and approval pages.
pub mod approval;
pub mod catalog;
pub mod delivery;
pub mod models;
pub mod orders;
mod routes;
pub mod spending;

use nuages::prelude::*;
use std::time::Duration;

pub fn app() -> App {
    let app = App::new("Shop")
        .accounts(Accounts::username().signup().password_confirmation())
        .commands()
        .audit_scopes()
        .health_checks("/ops/", Duration::from_secs(2))
        .command_images::<models::Purchase>(ImageOptions::default());
    delivery::register(routes::register(models::register(app)))
}
