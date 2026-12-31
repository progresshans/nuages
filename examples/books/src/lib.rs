//! A personal library extending Board, with a versioned publisher migration.
mod acquisitions;
#[cfg(feature = "html")]
mod admin;
mod authors;
mod book;
mod holds;
mod loans;
mod press;
mod publisher_links;
pub mod quotes;
mod reconcile_publishers;
#[cfg(feature = "html")]
pub mod shelves;
mod split_publishers;

use nuages::prelude::*;

/// Closed input for commands whose entire identity comes from the URL.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

pub fn app() -> App {
    loans::register(with_authors())
}

/// Optional staff-only location catalog. The personal book policy and
/// public library endpoints stay unchanged.
#[cfg(feature = "html")]
pub fn with_shelves() -> App {
    app().admin(shelves::register)
}

/// Add an audited acquisition register to a new or existing library.
pub fn with_acquisitions() -> App {
    acquisitions::register(app())
}

/// Opt in to pickup reservations on SQLite and PostgreSQL. Keep the
/// default library's loan and migration contracts portable across engines.
pub fn with_holds() -> App {
    holds::register(app())
}

/// The library after removing the reconciled free-text publisher (P24).
pub fn catalog() -> App {
    migrations(book::mount(press::mount(board_app::app())))
}

/// Independent migration branches. Each starts from the same catalog.
pub fn with_authors() -> App {
    let app = authors::register(catalog());
    #[cfg(feature = "html")]
    let app = app.admin(admin::register);
    app
}

pub fn with_loans() -> App {
    loans::register(catalog())
}

/// Author the intermediate schema and data files before retiring the source.
pub fn publisher_links() -> App {
    migrations(publisher_links::storage())
}

fn migrations(app: App) -> App {
    app.data_migration(
        DataMigration::new(
            "library.split_publishers",
            1,
            &["library.Book", "library.Publisher"],
            |db| Box::pin(split_publishers::split(db)),
        )
        // Both operations inspect existing books only. Neither seeds a
        // library. A fresh compact installation has no source rows.
        .source(include_str!("split_publishers.rs"))
        .skip_on_empty(),
    )
    .data_migration(
        DataMigration::new(
            "library.reconcile_publishers",
            1,
            &["library.Book", "library.Publisher"],
            |db| Box::pin(reconcile_publishers::reconcile(db)),
        )
        .requires("library.split_publishers", 1)
        .source(include_str!("reconcile_publishers.rs"))
        .skip_on_empty(),
    )
}
