use super::book::{Book, librarian};
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Publisher", table = "library_publisher", audit = Required)]
#[schema(fields(id, name, version))]
pub(super) struct Publisher {
    id: Key<Self>,
    #[column(label = "출판사명", unique, max_len = 255)]
    name: String,
    version: Revision,
}

impl Policy for Publisher {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(librarian) {
            Filter::all()
        } else {
            // The same restriction governs nested reads and assigning a
            // press_id. An unrelated reader cannot probe a private catalog.
            Filter::related(Book::PRESS, Book::scope(actor))
        }
    }

    fn can_create(actor: &Actor) -> bool {
        librarian(actor)
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        librarian(actor) && matches!(action, Action::Edit | Action::Delete)
    }

    fn can_admin(actor: &Actor) -> bool {
        librarian(actor)
    }
}

schema!(PressCard for Publisher, fields(id, name), read_only);

pub(super) fn card() -> Resource<Publisher> {
    Resource::new().read_as::<PressCard>()
}

pub(super) fn mount(app: App) -> App {
    let publishers = Resource::<Publisher>::new()
        .name("library.publishers")
        .api("/api/staff/publishers/")
        .narrow(|actor| {
            if actor.is_some_and(librarian) {
                Filter::all()
            } else {
                Filter::none()
            }
        })
        .with_schema(Schema::new().field(Publisher::NAME, FieldOptions::new().trim()))
        .order_by(Publisher::NAME.asc());

    #[cfg(feature = "html")]
    let publishers = publishers.admin(
        Admin::at("/admin/publishers/")
            .label("출판사")
            .column(Publisher::NAME),
    );
    app.mount(publishers)
}
