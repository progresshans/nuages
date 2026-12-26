//! A personal library extending Board, with a versioned publisher migration.
mod authors;
mod book;
mod loans;
mod press;
mod publisher_links;
mod reconcile_publishers;
mod split_publishers;

use nuages::prelude::*;

pub fn app() -> App {
    loans::register(with_authors())
}

/// The library after removing the reconciled free-text publisher (P24).
pub fn catalog() -> App {
    migrations(book::mount(press::mount(board_app::app())))
}

/// Independent migration branches. Each starts from the same catalog.
pub fn with_authors() -> App {
    authors::register(catalog())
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
