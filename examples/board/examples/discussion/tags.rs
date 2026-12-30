//! Editorial labels belong to many articles. Both the label and each
//! assignment have their own identity, permissions and change history.
use super::{Article, moderator, topic};
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "board.Tag", table = "board_tag", audit = Required)]
#[schema(fields(id, name, version))]
struct Tag {
    id: Key<Self>,
    #[column(label = "태그 이름", unique, max_len = 48)]
    name: String,
    version: Revision,
}

impl Policy for Tag {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }

    fn can_create(actor: &Actor) -> bool {
        moderator(actor)
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        moderator(actor) && matches!(action, Action::Edit | Action::Delete)
    }

    fn can_admin(actor: &Actor) -> bool {
        moderator(actor)
    }

    fn can_view_history(&self, actor: &Actor) -> bool {
        moderator(actor)
    }
}

#[derive(Model)]
#[model(name = "board.ArticleTag", table = "board_article_tag", audit = Required,
        unique(post, tag), index(tag))]
#[schema(fields(id, post(create_only), tag(create_only), version))]
struct ArticleTag {
    id: Key<Self>,
    #[column(label = "게시글 ID", on_delete = Restrict)]
    post: Ref<Article>,
    #[column(label = "태그 ID", on_delete = Restrict)]
    tag: Ref<Tag>,
    version: Revision,
}

impl Policy for ArticleTag {
    fn scope(_: Option<&Actor>) -> Filter<Self> {
        Filter::all()
    }

    fn can_create(actor: &Actor) -> bool {
        moderator(actor)
    }

    fn allows(&self, actor: &Actor, action: Action) -> bool {
        moderator(actor) && action == Action::Delete
    }

    fn can_admin(actor: &Actor) -> bool {
        moderator(actor)
    }

    fn can_view_history(&self, actor: &Actor) -> bool {
        moderator(actor)
    }
}

schema!(Label for Tag, fields(id, name), read_only);

pub(super) fn install(app: App) -> App {
    let tags = Resource::<Tag>::new()
        .name("board.tags")
        .api("/api/tags/")
        .with_schema(Schema::new().field(Tag::NAME, FieldOptions::new().trim()))
        .search(Tag::NAME);
    let links = Resource::<ArticleTag>::new()
        .name("board.article_tags")
        .nested(ArticleTag::POST, topic())
        .nested(ArticleTag::TAG, Resource::<Tag>::new().read_as::<Label>())
        .api("/api/article-tags/")
        .view(Route::list("discussion.tags", "/api/articles/{id}/tags/", for_article).public());
    #[cfg(feature = "html")]
    let (app, tags, links) = (
        app.template("digest.html", include_str!("digest.html"))
            .route(Route::page("discussion.digest", "/discussions/", digest).paged()),
        tags.admin(
            Admin::at("/admin/tags/")
                .group("Board")
                .label("태그 관리")
                .column(Tag::NAME)
                .history_with_names(),
        ),
        links.admin(
            Admin::at("/admin/article-tags/")
                .group("Board")
                .label("게시글 태그")
                .column(ArticleTag::POST)
                .column(ArticleTag::TAG)
                .history_with_names(),
        ),
    );
    app.mount(tags).mount(links)
}

async fn for_article(view: ListView<ArticleTag>) -> Result<Response> {
    let page = view
        .objects()
        .for_parent(ArticleTag::POST, view.path_key::<Article>("id")?)?
        .page(view.page()?)
        .await?;
    view.json(page)
}

#[cfg(feature = "html")]
async fn digest(ctx: Context) -> Result<Response> {
    use super::Comment;
    use serde_json::json;

    // Keep row and nested visibility from the mounted resources. The
    // grouping keys and revisions are not part of a rendered preview.
    schema!(DigestReply for Comment, fields(author, body, hidden), read_only);
    schema!(DigestTag for ArticleTag, fields(tag), read_only);

    let number = ctx.page()?;
    let mut report = ctx.snapshot().await?;
    let articles = report
        .resource::<Article>("board.cards")?
        .order_by(Article::ID.desc())
        .load_page(number)
        .await?;
    let comments = report
        .resource::<Comment>("board.comments")?
        .order_by(Comment::ID.desc());
    let articles = articles
        .prefetch_with(
            comments,
            Comment::POST,
            DigestReply::preview(2),
            Comment::ID.count(),
        )
        .await?;
    let tags = report
        .resource::<ArticleTag>("board.article_tags")?
        .order_by(ArticleTag::ID.asc());
    let articles = articles
        .prefetch(tags, ArticleTag::POST, DigestTag::preview(5))
        .await?
        .into_page();
    report.commit().await?;

    let links = ctx.page_links(&articles, "discussion.digest", &[], &[])?;
    let mut items = Vec::with_capacity(articles.items.len());
    for (id, ((article, (replies, total)), tags)) in articles.items {
        let key = id.to_string();
        let path = [("id", key.as_str())];
        items.push(json!({
            "article":article, "comments":replies, "comment_count":total.unwrap_or(0), "tags":tags,
            "post":ctx.url_for("board.page_articles_detail", &path)?,
            "thread":ctx.url_for("discussion.thread", &path)?,
            "all_tags":ctx.url_for("discussion.tags", &path)?,
        }));
    }
    ctx.template(
        "digest.html",
        json!({
            "items":items, "prev":links.prev, "next":links.next, "number":number,
        }),
    )
}
