use super::press::{self, Publisher};
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Book", table = "library_book", audit = Required)]
#[schema(fields(
    id,
    title,
    press,
    published_on,
    is_public,
    owner(fields(id, username)),
    staff_note,
    version
))]
pub(super) struct Book {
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
    #[column(label = "출판사", on_delete = Restrict)]
    press: Option<Ref<Publisher>>,
}

pub(super) fn librarian(user: &Actor) -> bool {
    user.is_staff() && user.can("library.manage")
}

impl Book {
    // Check visibility on the caller's snapshot or write transaction.
    // These commands need neither the owner's name nor the publisher card.
    pub(super) async fn require_visible(
        cmd: &mut Command,
        id: Key<Self>,
        extra: Filter<Self>,
    ) -> Result<()> {
        if cmd
            .resource::<Self>("library.books")?
            .filter(Self::ID.eq(id).and(extra))
            .exists()
            .await?
        {
            Ok(())
        } else {
            Err(Error::NotFound)
        }
    }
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

async fn mine(ctx: ListView<Book>) -> Result<Response> {
    let me = ctx.require_user()?;
    let owner = me.key_for::<User>().ok_or(Error::Forbidden)?;
    let page = ctx
        .objects()
        .filter_with(|b| b.owner.belongs_to(owner))
        .page(ctx.page()?)
        .await?;
    ctx.json(page)
}

pub(crate) fn mount(app: App) -> App {
    let b = Book::cols();
    let books = Resource::<Book>::new()
        .name("library.books")
        .api("/api/books/")
        .nested_with_picker(b.press, press::card(), Publisher::NAME)
        .view(Route::list("library.mine", "/api/my-books/", mine))
        .search(b.title)
        .filter_by(b.is_public)
        .order_by(b.id.desc());

    #[cfg(feature = "html")]
    let books = books
        .pages("/books/")
        .detail_template("library/detail.html")
        .admin(
            Admin::at("/admin/books/")
                .column(b.title)
                .column(b.press)
                .column(b.owner)
                .column(b.is_public),
        );

    #[cfg(feature = "html")]
    let app = app.template("library/detail.html", include_str!("detail.html"));

    app.mount(books)
}
