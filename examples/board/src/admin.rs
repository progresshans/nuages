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
}
