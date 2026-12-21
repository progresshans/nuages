use crate::articles::Article;
use nuages::prelude::*;

pub async fn mine(ctx: ListView<Article>) -> Result<Response> {
    let me = ctx.require_user()?;
    let page = ctx
        .objects()
        .filter(Article::AUTHOR.belongs_to(me.key_for().ok_or(Error::Forbidden)?))
        .page(ctx.page()?)
        .await?;
    ctx.json(page)
}
