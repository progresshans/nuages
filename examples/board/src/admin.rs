//! Keep the shared publishing policy on this protected resource.
use super::{Article, PUBLISH};
use nuages::prelude::*;

pub(super) fn posts() -> Admin<Article> {
    Admin::default()
        .group("Board")
        .history_with_names()
        .column(Article::TITLE)
        .column(Article::AUTHOR)
        .column(Article::PUBLISHED)
        .action(PUBLISH)
        .bulk_action(PUBLISH)
        .action_with(
            AdminAction::new("export", export_titles)
                .label("Export titles")
                .read_only()
                .on_detail()
                .allow_all(),
        )
}

// Editors may export the visible title and publication state, never the
// private review note or raw author key. No public route is installed.
async fn export_titles(articles: AdminSelection<Article>) -> Result<AdminResult> {
    let rows = articles.values(|a| (a.title, a.published))?;
    Ok(articles.respond(Response::json_attachment("articles.json", rows)?))
}
