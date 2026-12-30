use nuages::prelude::*;

#[derive(Model)]
#[model(name = "library.Book", table = "library_book", audit = Required)]
#[schema(fields(
    id,
    title,
    published_on,
    is_public,
    owner(fields(id, username)),
    staff_note,
    version
))]
pub struct Book {
    pub id: Key<Book>,
    #[column(label = "책 제목", max_len = 120)]
    pub title: String,
    #[column(label = "출간일")]
    pub published_on: Option<Date>,
    #[column(label = "공개", default = false)]
    pub is_public: bool,
    #[column(on_delete = Restrict, from_actor)]
    pub owner: Ref<User>,
    #[column(label = "직원 메모", multiline)]
    pub staff_note: Option<String>,
    pub version: Revision,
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

async fn mine(ctx: ListView<Book>) -> Result<Response> {
    let me = ctx.require_user()?;
    let owner = me.key_for::<User>().ok_or(Error::Forbidden)?;
    let page = ctx
        .objects()
        .filter(|b| b.owner.belongs_to(owner))
        .page(ctx.page()?)
        .await?;
    ctx.json(page)
}

pub(crate) fn mount(app: App) -> App {
    let b = Book::cols();
    let books = Resource::<Book>::new()
        .name("library.books")
        .api("/api/books/")
        .view(Route::list("library.mine", "/api/my-books/", mine))
        .search(b.title)
        .filter_by(b.is_public)
        .order_by_expr(b.id.desc());

    #[cfg(feature = "html")]
    let books = books
        .pages("/books/")
        .detail_template("library/detail.html")
        .admin(
            Admin::at("/admin/books/")
                .column(b.title)
                .column(b.owner)
                .column(b.is_public),
        );

    #[cfg(feature = "html")]
    let app = app.template(
        "library/detail.html",
        include_str!("../templates/library/detail.html"),
    );

    app.mount(books)
}
