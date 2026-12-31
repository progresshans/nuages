//! Add discussions to the existing Board without changing its Article model.
use board_app::Article;
use nuages::prelude::*;

#[path = "tags.rs"]
mod tags;

const HIDE: Action = Action::named("board.hide_comment");
const RESTORE: Action = Action::named("board.restore_comment");
const COMMENTS: ResourceHandle<Comment> = ResourceHandle::new("board.comments");

#[derive(Model)]
#[model(name = "board.Comment", table = "board_comment", audit = Required, index(post))]
#[schema(fields(
    id,
    post(create_only),
    body,
    author(fields(id, username)),
    hidden(read_only),
    version
))]
struct Comment {
    id: Key<Self>,
    #[column(label = "게시글 ID", on_delete = Restrict)]
    post: Ref<Article>,
    #[column(label = "댓글", multiline)]
    body: String,
    #[column(from_actor, on_delete = Restrict)]
    author: Ref<User>,
    #[column(label = "숨김", default = false)]
    hidden: bool,
    version: Revision,
}

fn moderator(actor: &Actor) -> bool {
    <Article as Policy>::can_admin(actor)
}

impl Policy for Comment {
    fn scope(actor: Option<&Actor>) -> Filter<Self> {
        if actor.is_some_and(moderator) {
            Filter::all()
        } else {
            Self::HIDDEN.eq(false)
        }
    }

    fn can_create(_actor: &Actor) -> bool {
        true
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        let own = Some(self.author.id()) == actor.key_for::<User>() && !self.hidden;
        match action {
            Action::Edit => own,
            Action::Delete => own || moderator(actor),
            HIDE => moderator(actor) && !self.hidden,
            RESTORE => moderator(actor) && self.hidden,
            _ => false,
        }
    }

    fn can_admin(actor: &Actor) -> bool {
        moderator(actor)
    }

    fn can_view_history(&self, actor: &Actor) -> bool {
        moderator(actor)
    }
}

schema!(Topic for Article, fields(id, title), read_only);
schema!(Reply for Comment, fields(id, post, author, body), read_only);

fn topic() -> Resource<Article> {
    // Publication is one-way in Board. Only published posts can start a
    // thread, even for the draft owner. The parent cannot change on edit.
    Resource::<Article>::new()
        .read_as::<Topic>()
        .narrow(|_| Article::PUBLISHED.eq(true))
}

pub fn app() -> App {
    let app = without_desk();
    #[cfg(feature = "french")]
    let app = app.locale(desk_kit::french_locale());
    desk_kit::install(app)
}

/// Keep the existing numbered discussion and add a forward-only feed.
/// A deployment can supply one stable key to all its replicas.
pub fn with_feed(key: CursorKey) -> App {
    let key = std::sync::Arc::new(key);
    app().mount(
        Resource::<Comment>::new()
            .name("board.comment_feed")
            .read_as::<Reply>()
            .nested(Comment::POST, topic())
            .page_size(2)
            .view(
                Route::cursor_list(
                    "discussion.feed",
                    "/api/articles/{id}/comments/feed/",
                    move |view: ListView<Comment>| {
                        let key = key.clone();
                        async move {
                            let page = view
                                .objects()
                                .for_parent(Comment::POST, view.path_key::<Article>("id")?)?
                                .cursor_page(&key, view.query("after")?)
                                .await?;
                            view.json(page)
                        }
                    },
                )
                .public(),
            ),
    )
}

/// The same discussion host can run its original notice-only migration.
pub fn without_desk() -> App {
    let comments = COMMENTS
        .builder()
        .nested(Comment::POST, topic())
        .with_schema(Schema::new().field(Comment::BODY, FieldOptions::new().trim()))
        .api("/api/comments/")
        .search(Comment::BODY)
        .view(
            Route::list(
                "discussion.api",
                "/api/articles/{id}/comments/",
                thread_json,
            )
            .public(),
        )
        .action(HIDE, "hide", |_| Ok(vec![Comment::HIDDEN.set(true)]))
        .action(RESTORE, "restore", |_| Ok(vec![Comment::HIDDEN.set(false)]));
    let app = board_app::app();
    #[cfg(feature = "html")]
    let (app, comments) = (
        app.template("detail.html", include_str!("detail.html"))
            .template("thread.html", include_str!("thread.html")),
        comments
            .pages("/comments/")
            .view(
                Route::list_page("discussion.thread", "/articles/{id}/comments/", thread_page)
                    .public(),
            )
            .admin(
                Admin::at("/admin/comments/")
                    .group("Board")
                    .label("댓글 관리")
                    .column(Comment::BODY)
                    .column(Comment::POST)
                    .column(Comment::AUTHOR)
                    .column(Comment::HIDDEN)
                    .filter_by(Comment::HIDDEN)
                    .action(HIDE)
                    .action_label_for(HIDE, "숨기기")
                    .action(RESTORE)
                    .action_label_for(RESTORE, "복원")
                    .history_with_names(),
            ),
    );
    tags::install(app.mount(comments))
}

async fn thread(view: &ListView<Comment>) -> Result<Page<serde_json::Value>> {
    view.objects()
        .for_parent(Comment::POST, view.path_key::<Article>("id")?)?
        .page(view.page()?)
        .await
}

async fn thread_json(view: ListView<Comment>) -> Result<Response> {
    view.json(thread(&view).await?)
}

#[cfg(feature = "html")]
async fn thread_page(view: ListView<Comment>) -> Result<Response> {
    use serde_json::json;

    let rows = thread(&view).await?;
    let path = [("id", view.param("id")?)];
    let links = view.page_links(&rows, "discussion.thread", &path, &[])?;
    let items = rows
        .items
        .into_iter()
        .map(|comment| {
            let id = comment["id"].as_str().ok_or(Error::Internal)?;
            let url = view.url_for("board.page_comments_detail", &[("id", id)])?;
            Ok(json!({"comment":comment, "url":url}))
        })
        .collect::<Result<Vec<_>>>()?;
    view.template(
        "thread.html",
        json!({
            "post":view.url_for("board.page_articles_detail", &path)?,
            "all":view.url_for("board.page_comments_list", &[])?,
            "api":view.page_url(rows.page, "discussion.api", &path, &[])?,
            "items":items,"prev":links.prev,"next":links.next,"number":rows.page,
        }),
    )
}
