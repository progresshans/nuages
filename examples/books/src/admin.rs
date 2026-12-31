//! The librarian policy protects books. Model grants let other editors
//! correct a shared byline without gaining access to private books.
use super::{authors::Author, book::BOOKS};
use nuages::prelude::*;

pub(super) fn catalog(admin: &mut AdminSite) {
    admin
        .resource(BOOKS)
        .list(|b| (b.title, b.press, b.owner, b.is_public));
}

pub(super) fn register(admin: &mut AdminSite) {
    admin
        .register::<Author>()
        .field(Author::NAME, FieldOptions::new().trim())
        .list(|a| (a.id, a.name))
        .search(|a| a.name)
        .order_by(|a| a.name.asc())
        .page_for(
            "bylines",
            "Download bylines",
            |actor| actor.can_model::<Author>(Permission::Change),
            |_, rows| Response::json_attachment("bylines.json", rows),
        );
}
