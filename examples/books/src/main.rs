use nuages::{Error, Result};
use std::env::{self, VarError};

fn main() -> Result<()> {
    // A single executable can draft both branches against the same old
    // catalog. Never accidentally serve an intermediate declaration.
    let app = match env::var("BOOKS_MIGRATION_STAGE") {
        Err(VarError::NotPresent) => books_app::app(),
        Ok(stage) if env::args_os().nth(1).is_some_and(|s| s == "migrations") => {
            match stage.as_str() {
                "catalog" => books_app::catalog(),
                "authors" => books_app::with_authors(),
                "loans" => books_app::with_loans(),
                _ => return Err(Error::Invalid("unknown Books migration stage")),
            }
        }
        _ => {
            return Err(Error::Invalid(
                "BOOKS_MIGRATION_STAGE is for migrations only",
            ));
        }
    };
    app.run()
}
