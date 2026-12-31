mod admin;
mod models;
mod routes;

pub use models::Note;
use nuages::prelude::*;

pub fn app() -> App {
    App::new("Notes")
        .accounts(Accounts::username().signup().password_confirmation())
        .admin(admin::register)
        .mount(routes::notes().pages("/notes/"))
}
