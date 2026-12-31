//! Route declarations, response schemas and handlers in one application.
mod approvals;
pub(super) mod checkout;

use crate::{
    catalog::{self, ProductView},
    orders::{self, Receipt},
    spending,
};
use nuages::prelude::*;

pub fn register(app: App) -> App {
    let app = approvals::register(app);
    let app = checkout::register(app);
    app.route(
        Route::get_typed(
            "shop.products",
            "/api/organizations/{org}/products/",
            products,
        )
        .paged(),
    )
    .route(Route::get_typed(
        "shop.product",
        "/api/organizations/{org}/products/{id}/",
        product,
    ))
    .route(Route::get_typed("shop.orders", "/api/organizations/{org}/orders/", purchases).paged())
    .route(Route::get_typed(
        "shop.order",
        "/api/organizations/{org}/orders/{id}/",
        purchase,
    ))
    .route(
        Route::get_typed(
            "shop.spending",
            "/api/organizations/{org}/spending/",
            |ctx| async move {
                ctx.read_with(async |db| {
                    spending::report(db, ctx.path_key("org")?, ctx.page()?).await
                })
                .await
            },
        )
        .paged(),
    )
    .route(Route::post_typed(
        "shop.acknowledge",
        "/api/organizations/{org}/spending/acknowledge/",
        |ctx, input: spending::Selection| async move {
            spending::acknowledge(ctx.command().await?, ctx.path_key("org")?, input).await
        },
    ))
    .route(Route::image(
        "shop.attachment",
        "/api/organizations/{org}/orders/{id}/image/",
        |ctx| image(ctx, false),
    ))
    .route(Route::image(
        "shop.thumbnail",
        "/api/organizations/{org}/orders/{id}/thumb/",
        |ctx| image(ctx, true),
    ))
}

async fn products(ctx: Context) -> Result<Page<ProductView>> {
    catalog::list(ctx.snapshot().await?, ctx.path_key("org")?, ctx.page()?).await
}

async fn product(ctx: Context) -> Result<ProductView> {
    catalog::get(
        ctx.snapshot().await?,
        ctx.path_key("org")?,
        ctx.path_key("id")?,
    )
    .await
}

async fn purchases(ctx: Context) -> Result<Page<Receipt>> {
    orders::list(ctx.snapshot().await?, ctx.path_key("org")?, ctx.page()?).await
}

async fn purchase(ctx: Context) -> Result<Receipt> {
    orders::get(
        ctx.snapshot().await?,
        ctx.path_key("org")?,
        ctx.path_key("id")?,
    )
    .await
}

async fn image(ctx: Context, thumb: bool) -> Result<Response> {
    let (bytes, mime) = orders::image(
        ctx.snapshot().await?,
        ctx.path_key("org")?,
        ctx.path_key("id")?,
        thumb,
    )
    .await?;
    Response::image(bytes, mime)
}
