use crate::articles::Article;
use nuages::prelude::*;

pub async fn mine(ctx: ListView<Article>) -> Result<Response> {
    let me = ctx.require_user()?;
    let requested = PageRequest {
        number: ctx.page()?,
        size: ctx.query::<u32>("size")?,
    };
    let page = ctx
        .objects()
        .filter_expr(Article::AUTHOR.belongs_to(me.key_for().ok_or(Error::Forbidden)?))
        .page(requested)
        .await?;
    ctx.json(page)
}
