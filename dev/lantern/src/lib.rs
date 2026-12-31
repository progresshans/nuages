//! Lantern. A signed-in visitor asks a question. Staff can edit the question
//! at the desk and inspect its change history.
mod admin;
mod desk;
mod models;

pub use desk::{QUESTIONS, suggestions};
pub use models::*;
use nuages::prelude::*;

fn accounts() -> Accounts {
    Accounts::username().signup().password_confirmation()
}

pub fn app() -> App {
    App::new("Lantern")
        .accounts(accounts())
        .admin_site("/admin/")
        .module("desk", desk::install)
}
