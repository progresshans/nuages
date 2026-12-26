//! A personal library extending Board, with a versioned publisher migration.
mod book;
mod press;
mod publisher_links;
mod reconcile_publishers;
mod split_publishers;

use nuages::prelude::*;

pub fn app() -> App {
    migrations(book::mount(press::mount(board_app::app())))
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
        .source(include_str!("split_publishers.rs")),
    )
    .data_migration(
        DataMigration::new(
            "library.reconcile_publishers",
            1,
            &["library.Book", "library.Publisher"],
            |db| Box::pin(reconcile_publishers::reconcile(db)),
        )
        .source(include_str!("reconcile_publishers.rs")),
    )
}
