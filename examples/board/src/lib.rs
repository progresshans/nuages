//! A user application. All framework imports come from the public facade.
mod articles;
mod views;

pub use articles::Article;
use articles::{PUBLISH, publish};
use nuages::prelude::*;

schema!(ArticleCard for Article, fields(id, title, author), read_only);
pub const CARDS: ResourceHandle<Article> = ResourceHandle::new("board.cards");

pub fn app() -> App {
    let app = App::new("Board");
    #[cfg(feature = "html")]
    let app = app.admin_site("/admin/");
    app.accounts(accounts()).mount(posts()).mount(cards())
}

fn accounts() -> Accounts {
    Accounts::username()
        .signup()
        .password_confirmation()
        .login_failure_limit(10, 300)
        .local_mailbox()
}

fn posts() -> Resource<Article> {
    let posts = Resource::new()
        .name("board.articles")
        .operation_prefix("articles")
        .default_api()
        .view(Route::list("mine", "/api/mine/", views::mine).query(QueryParam::integer("size")))
        .search(Article::TITLE)
        .filter_by(Article::PUBLISHED)
        .order_by(|row| row.id)
        .page_size(10)
        .action(PUBLISH, "publish", publish)
        .notify(PUBLISH);

    #[cfg(feature = "html")]
    let posts = posts
        .default_pages()
        .editorial(post_layout())
        .admin(post_admin());
    #[cfg(feature = "images")]
    let posts = posts.cover(ImageOptions::default());
    posts
}

fn cards() -> Resource<Article> {
    CARDS
        .builder()
        .operation_prefix("cards")
        .read_as::<ArticleCard>()
        .narrow(|_| Article::PUBLISHED.eq(true))
        .default_api()
}

#[cfg(feature = "html")]
fn post_layout() -> nuages::Editorial<Article> {
    nuages::Editorial::new(Article::TITLE, Article::CONTENT)
        .byline(Article::AUTHOR)
        .aside(Article::REVIEW_NOTE)
        .publication(Article::PUBLISHED, PUBLISH)
}

#[cfg(feature = "html")]
fn post_admin() -> Admin<Article> {
    Admin::default()
        .group("Board")
        .history_with_names()
        .column(Article::TITLE)
        .column(Article::AUTHOR)
        .column(Article::PUBLISHED)
        .action(PUBLISH)
        .bulk_action(PUBLISH)
}
