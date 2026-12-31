use nuages::prelude::*;

#[derive(Model)]
#[model(name = "board.Article", table = "board_article", audit = Required)]
#[schema(fields(
    id,
    title,
    content,
    author(fields(id, username)),
    published(read_only),
    review_note,
    version
))]
pub struct Article {
    pub id: Key<Article>,
    #[column(label = "제목", max_len = 120)]
    pub title: String,
    #[column(label = "본문", multiline)]
    pub content: String,
    #[column(on_delete = Restrict, from_actor)]
    pub author: Ref<User>,
    #[column(default = false)]
    pub published: bool,
    #[column(multiline)]
    pub review_note: Option<String>,
    pub version: Revision,
    #[cfg(feature = "images")]
    #[image]
    pub cover: Image<Self>,
}

pub const PUBLISH: Action = Action::named("board.publish");

impl Policy for Article {
    fn scope(user: Option<&Actor>) -> Filter<Self> {
        let public = Self::PUBLISHED.eq(true);
        match user {
            Some(editor) if editor.can(PUBLISH.name()) => Filter::all(),
            Some(writer) => match writer.key_for::<User>() {
                Some(id) => public.or(Self::AUTHOR.belongs_to(id)),
                None => Filter::none(),
            },
            None => public,
        }
    }

    fn can_create(_user: &Actor) -> bool {
        true
    }

    fn allows(&self, user: &Actor, action: Action) -> bool {
        let editor = user.can(PUBLISH.name());
        match action {
            Action::Edit | Action::Delete => {
                editor || (Some(self.author.id()) == user.key_for() && !self.published)
            }
            PUBLISH => editor && !self.published,
            _ => false,
        }
    }

    fn fields(user: Option<&Actor>) -> FieldAccess<Self> {
        let mut fields = FieldAccess::schema();
        if !user.is_some_and(|a| a.can(PUBLISH.name())) {
            fields.hide(Self::REVIEW_NOTE);
        }
        fields
    }

    fn can_view_history(&self, user: &Actor) -> bool {
        Self::can_admin(user)
    }

    fn can_admin(user: &Actor) -> bool {
        user.is_staff() && user.can(PUBLISH.name())
    }
}

pub fn publish(_row: &Article) -> Result<Vec<Assignment<Article>>> {
    Ok(vec![Article::PUBLISHED.set(true)])
}
