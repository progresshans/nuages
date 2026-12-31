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
const ARTICLE_TAGS: ResourceHandle<ArticleTag> = ResourceHandle::new("board.article_tags");

pub(super) fn install(app: App) -> App {
    let tags = Resource::<Tag>::new()
        .name("board.tags")
        .api("/api/tags/")
        .with_schema(Schema::new().field(Tag::NAME, FieldOptions::new().trim()))
        .search(Tag::NAME);
    let links = ARTICLE_TAGS
        .builder()
        .nested(ArticleTag::POST, topic())
        .nested(ArticleTag::TAG, Resource::<Tag>::new().read_as::<Label>())
        .api("/api/article-tags/")
        .view(Route::list("discussion.tags", "/api/articles/{id}/tags/", for_article).public());
    #[cfg(feature = "html")]
    let (app, tags, links) = (
        app.template("digest.html", include_str!("digest.html"))
            .route(Route::page("discussion.digest", "/discussions/", digest::view).paged()),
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
mod digest {
    use super::super::{COMMENTS, Comment};
    use super::{ARTICLE_TAGS, ArticleTag};
    use board_app::CARDS;
    use nuages::prelude::*;
    use serde::Serialize;
    use serde_json::Value;

    // Preserve per-row field omission by keeping each authorized projection
    // intact. Neither the grouping column nor revisions belong in a preview.
    schema!(DigestReply for Comment, fields(author, body, hidden), read_only);
    schema!(DigestTag for ArticleTag, fields(tag), read_only);

    #[derive(Serialize)]
    struct Discussion {
        article: Value,
        comments: Page<Value>,
        comment_count: i64,
    }

    #[derive(Serialize)]
    struct Entry {
        #[serde(flatten)]
        discussion: Discussion,
        tags: Page<Value>,
        post: String,
        thread: String,
        all_tags: String,
    }

    #[derive(Serialize)]
    struct Digest {
        items: Vec<Entry>,
        number: u32,
        #[serde(flatten)]
        links: PageLinks,
    }

    pub(super) async fn view(ctx: Context) -> Result<Response> {
        let number = ctx.page()?;
        let mut report = ctx.snapshot().await?;
        let articles = CARDS
            .read(&mut report)?
            .order_by(|row| row.id)
            .load_page(number)
            .await?;
        let comments = COMMENTS.read(&mut report)?.order_by(|row| row.id);
        let discussions = articles
            .attach_summary(
                comments,
                Comment::POST,
                DigestReply::preview(2),
                Comment::ID.count(),
                |_, article, comments, total| {
                    Ok(Discussion {
                        article,
                        comments,
                        comment_count: total.unwrap_or(0),
                    })
                },
            )
            .await?;
        let tags = ARTICLE_TAGS.read(&mut report)?.order_by(|row| row.id.asc());
        let entries = discussions
            .attach_preview(
                tags,
                ArticleTag::POST,
                DigestTag::preview(5),
                |id, discussion, tags| {
                    let key = id.to_string();
                    let path = [("id", key.as_str())];
                    Ok(Entry {
                        discussion,
                        tags,
                        post: ctx.url_for("board.page_articles_detail", &path)?,
                        thread: ctx.url_for("discussion.thread", &path)?,
                        all_tags: ctx.url_for("discussion.tags", &path)?,
                    })
                },
            )
            .await?
            .into_rows();
        report.commit().await?;

        let links = ctx.page_links(&entries, "discussion.digest", &[], &[])?;
        ctx.template(
            "digest.html",
            Digest {
                items: entries.items,
                number,
                links,
            },
        )
    }
}
