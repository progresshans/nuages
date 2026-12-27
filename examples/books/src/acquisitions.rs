//! Purchasing records stay separate from the public catalog. The purchase
//! date and local delivery slot are distinct from the UTC intake timestamp.
use super::book::{Book, librarian};
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Acquisition", table = "library_acquisition",
        audit = Required, index(book, purchased_on))]
#[schema(fields(
    id,
    book,
    purchased_on,
    delivery_slot,
    received_at,
    price,
    paid,
    version
))]
struct Acquisition {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    book: Ref<Book>,
    #[column(native, label = "구입일")]
    purchased_on: Date,
    #[column(native, label = "수령 희망 시각")]
    delivery_slot: Option<LocalTime>,
    #[column(native, label = "입고 시각")]
    received_at: Option<UtcDateTime>,
    #[column(native, label = "구입액 (USD)")]
    price: Decimal<12, 2>,
    #[column(native, default = false, label = "지급 완료")]
    paid: bool,
    version: Revision,
}

impl Policy for Acquisition {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(librarian) {
            Filter::all()
        } else {
            Filter::none()
        }
    }
    fn can_create(actor: &Actor) -> bool {
        librarian(actor)
    }
    fn allows(&self, actor: &Actor, action: Action) -> bool {
        librarian(actor) && action == Action::Edit
    }
    fn can_admin(actor: &Actor) -> bool {
        librarian(actor)
    }
    fn can_view_history(&self, actor: &Actor) -> bool {
        librarian(actor)
    }
}

schema!(CatalogEntry for Book, fields(id, title), read_only);

pub(super) fn register(app: App) -> App {
    let a = Acquisition::cols();
    let purchases = Resource::<Acquisition>::new()
        .name("library.acquisitions")
        .api("/api/staff/acquisitions/")
        .nested(a.book, Resource::<Book>::new().read_as::<CatalogEntry>())
        .filter_by(a.paid)
        .order_by(a.purchased_on.desc());

    #[cfg(feature = "html")]
    let purchases = purchases.admin(
        Admin::at("/admin/acquisitions/")
            .label("구입 대장")
            .column(a.purchased_on)
            .column(a.price)
            .column(a.paid)
            .history_with_names(),
    );
    app.mount(purchases)
}
