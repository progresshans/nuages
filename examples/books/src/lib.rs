//! A personal library extending Board, with a versioned publisher migration.
mod book;
mod press;
mod split_publishers;

use nuages::prelude::*;

pub fn app() -> App {
    let app = book::mount(press::mount(board_app::app()));
    app.data_migration(
        DataMigration::new(
            "library.split_publishers",
            1,
            &["library.Book", "library.Publisher"],
            |db| Box::pin(split_publishers::split(db)),
        )
        .source(include_str!("split_publishers.rs")),
    )
}
