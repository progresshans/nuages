//! Add discussions to the existing Board without changing its Article model.
use board_app::Article;
use nuages::prelude::*;

const HIDE: Action = Action::named("board.hide_comment");
const RESTORE: Action = Action::named("board.restore_comment");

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

pub fn app() -> App {
    // Publication is one-way in Board. Only published posts can start a
    // thread, even for the draft owner. The parent cannot change on edit.
    let topic = Resource::<Article>::new()
        .schema::<Topic>()
        .narrow(|_| Article::PUBLISHED.eq(true));
    let comments = Resource::<Comment>::new()
        .name("board.comments")
        .nested(Comment::POST, topic)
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
                    .filter(Comment::HIDDEN)
                    .action(HIDE)
                    .action_label("숨기기")
                    .action(RESTORE)
                    .action_label("복원")
                    .history_with_names(),
            ),
    );
    desk_kit::install(app.mount(comments))
}

async fn thread(view: &ListView<Comment>) -> Result<serde_json::Value> {
    view.objects()
        .filter(Comment::POST.belongs_to(view.path_key("id")?))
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
    let items = rows["items"]
        .as_array()
        .ok_or(Error::Internal)?
        .iter()
        .map(|comment| {
            let id = comment["id"].as_str().ok_or(Error::Internal)?;
            let url = view.url_for("board.page_comments_detail", &[("id", id)])?;
            Ok(json!({"comment":comment, "url":url}))
        })
        .collect::<Result<Vec<_>>>()?;
    let page = view.page()?;
    let path = [("id", view.param("id")?)];
    let link = |name, n: u32| view.url_for_query(name, &path, &[("page", &n.to_string())]);
    let prev = (page > 1)
        .then(|| link("discussion.thread", page - 1))
        .transpose()?;
    let next = page
        .checked_add(1)
        .filter(|_| rows["has_next"] == true)
        .map(|n| link("discussion.thread", n))
        .transpose()?;
    view.template(
        "thread.html",
        json!({
            "post":view.url_for("board.page_articles_detail", &path)?,
            "all":view.url_for("board.page_comments_list", &[])?,
            "api":link("discussion.api", page)?,
            "items":items,"prev":prev,"next":next,"number":page,
        }),
    )
}
