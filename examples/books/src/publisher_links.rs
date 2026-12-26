//! Migration-only snapshot between the free-text and final Books apps.
//! Use this shape to record data steps while both columns still exist.
use super::press::Publisher;
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Book", table = "library_book", audit = Required)]
struct Book {
    id: Key<Self>,
    #[column(max_len = 120)]
    title: String,
    published_on: Option<Date>,
    #[column(default = false)]
    is_public: bool,
    #[column(on_delete = Restrict, from_actor)]
    owner: Ref<User>,
    staff_note: Option<String>,
    version: Revision,
    #[column(private)]
    publisher: Option<String>,
    #[column(on_delete = Restrict)]
    press: Option<Ref<Publisher>>,
}

pub(super) fn storage() -> App {
    board_app::app().model::<Publisher>().model::<Book>()
}
