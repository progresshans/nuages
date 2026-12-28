//! A user application. All framework imports come from the public facade.
mod articles;
mod views;

pub use articles::Article;
use articles::{PUBLISH, publish};
use nuages::prelude::*;

schema!(ArticleCard for Article, fields(id, title, author), read_only);

pub fn app() -> App {
    let posts = Resource::<Article>::new()
        .name("board.articles")
        .operation_prefix("articles")
        .api("/api/articles/")
        .view(Route::list("mine", "/api/mine/", views::mine))
        .search(Article::TITLE)
        .filter_by(Article::PUBLISHED)
        .order_by(Article::ID.desc())
        .page_size(10)
        .action(PUBLISH, "publish", publish)
        .notify(PUBLISH);

    #[cfg(feature = "html")]
    let posts = posts
        .pages("/articles/")
        .editorial(
            nuages::Editorial::new(Article::TITLE, Article::CONTENT)
                .byline(Article::AUTHOR)
                .aside(Article::REVIEW_NOTE)
                .publication(Article::PUBLISHED, PUBLISH),
        )
        .admin(
            Admin::at("/admin/articles/")
                .group("Board")
                .history_with_names()
                .column(Article::TITLE)
                .column(Article::AUTHOR)
                .column(Article::PUBLISHED)
                .action(PUBLISH)
                .bulk_action(PUBLISH),
        );

    #[cfg(feature = "images")]
    let posts = posts.cover(ImageOptions::default());

    let cards = Resource::<Article>::new()
        .name("board.cards")
        .operation_prefix("cards")
        .read_as::<ArticleCard>()
        .narrow(|_| Article::PUBLISHED.eq(true))
        .api("/api/cards/");

    let app = App::new("Board");
    #[cfg(feature = "html")]
    let app = app.admin_site("/admin/");
    app.accounts(
        Accounts::username()
            .signup()
            .password_confirmation()
            .local_mailbox(),
    )
    .mount(posts)
    .mount(cards)
}
