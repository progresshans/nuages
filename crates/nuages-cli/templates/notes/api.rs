mod models;
mod routes;

pub use models::Note;
use nuages::prelude::*;

pub fn app() -> App {
    App::new("Notes")
        .api_only()
        .accounts(Accounts::username().signup().password_confirmation())
        .mount(routes::notes())
}
