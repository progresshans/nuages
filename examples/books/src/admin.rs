//! Editors correct a shared byline without gaining access to private books.
use super::authors::Author;
use nuages::prelude::*;

pub(super) fn register(site: &mut AdminSite) {
    site.register::<Author>();
}
