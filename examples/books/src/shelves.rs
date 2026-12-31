//! Staff maintain physical locations and their labeled sections.
//! This optional catalog grants no access to loans or personal books.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Room", table = "library_room")]
pub struct Room {
    id: Key<Self>,
    #[column(unique, max_len = 80)]
    pub label: String,
}

#[derive(Model)]
#[model(name = "library.Shelf", table = "library_shelf", unique(room, code))]
pub struct Shelf {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    pub room: Ref<Room>,
    #[column(
        max_len = 32,
        index,
        db_tablespace = "pg_default",
        db_comment = "Shelf code within a room"
    )]
    pub code: String,
    version: Revision,
}

#[derive(Model)]
#[model(
    name = "library.Section",
    table = "library_section",
    unique(shelf, label)
)]
pub struct Section {
    id: Key<Self>,
    #[column(on_delete=Restrict)]
    pub shelf: Ref<Shelf>,
    #[column(max_len = 48)]
    pub label: String,
    version: Revision,
}

pub(super) fn register(admin: &mut AdminSite) {
    admin.register::<Room>().search(|r| r.label);
    admin
        .register::<Shelf>()
        .list(|s| (s.id, s.code))
        .search(|s| s.code)
        .autocomplete(|s| s.room.label)
        .inline::<Section>();
}
