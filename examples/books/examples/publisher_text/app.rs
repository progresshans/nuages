//! Frozen storage and API for the optional publisher column in tutorial step 6.
//! This fixture must still open before the publisher table has been created.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Book", table = "library_book", audit = Required)]
#[schema(fields(
    id,
    title,
    publisher,
    published_on,
    is_public,
    owner(fields(id, username)),
    staff_note,
    version
))]
struct Book {
    id: Key<Book>,
    #[column(label = "책 제목", max_len = 120)]
    title: String,
    #[column(label = "출간일")]
    published_on: Option<Date>,
    #[column(label = "공개", default = false)]
    is_public: bool,
    #[column(on_delete = Restrict, from_actor)]
    owner: Ref<User>,
    #[column(label = "직원 메모", multiline)]
    staff_note: Option<String>,
    version: Revision,
    #[column(label = "출판사")]
    publisher: Option<String>,
}

fn librarian(user: &Actor) -> bool {
    user.is_staff() && user.can("library.manage")
}

impl Policy for Book {
    fn scope(user: Option<&Actor>) -> Filter<Self> {
        let public = Self::IS_PUBLIC.eq(true);
        match user {
            Some(user) if librarian(user) => Filter::all(),
            Some(user) => match user.key_for::<User>() {
                Some(id) => public.or(Self::OWNER.belongs_to(id)),
                None => Filter::none(),
            },
            None => public,
        }
    }

    fn can_create(_user: &Actor) -> bool {
        true
    }

    fn allows(&self, user: &Actor, action: Action) -> bool {
        matches!(action, Action::Edit | Action::Delete)
            && (librarian(user) || Some(self.owner.id()) == user.key_for())
    }

    fn fields(user: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !user.is_some_and(librarian) {
            fields.hide(Self::STAFF_NOTE);
        }
        fields
    }

    fn can_admin(user: &Actor) -> bool {
        librarian(user)
    }
}

pub fn app() -> App {
    board_app::app().mount(
        Resource::<Book>::new()
            .name("library.books")
            .api("/api/books/"),
    )
}
