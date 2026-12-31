//! Editors correct a shared byline without gaining access to private books.
use super::authors::Author;
use nuages::prelude::*;

pub(super) fn register(site: &mut AdminSite) {
    site.register::<Author>()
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
