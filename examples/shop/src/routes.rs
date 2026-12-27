//! Route declarations, response schemas and handlers in one application.
mod approvals;
mod checkout;

use crate::{
    catalog::{self, List, ProductView},
    orders::{self, Receipt},
    spending,
};
use nuages::{dto, prelude::*};

pub fn register(app: App) -> App {
    let app = approvals::register(app);
    let app = checkout::register(app);
    app.route(
        Route::get(
            "shop.products",
            "/api/organizations/{org}/products/",
            dto::response::<List<ProductView>>,
            products,
        )
        .paged(),
    )
    .route(Route::get(
        "shop.product",
        "/api/organizations/{org}/products/{id}/",
        dto::response::<ProductView>,
        product,
    ))
    .route(
        Route::get(
            "shop.orders",
            "/api/organizations/{org}/orders/",
            dto::response::<List<Receipt>>,
            purchases,
        )
        .paged(),
    )
    .route(Route::get(
        "shop.order",
        "/api/organizations/{org}/orders/{id}/",
        dto::response::<Receipt>,
        purchase,
    ))
    .route(
        Route::get(
            "shop.spending",
            "/api/organizations/{org}/spending/",
            dto::response::<spending::Report>,
            |ctx| async move {
                let report =
                    spending::report(ctx.snapshot().await?, ctx.path_key("org")?, ctx.page()?)
                        .await?;
                ctx.json(report)
            },
        )
        .paged(),
    )
    .route(Route::post(
        "shop.acknowledge",
        "/api/organizations/{org}/spending/acknowledge/",
        dto::request::<spending::Selection>,
        dto::response::<spending::Acknowledgement>,
        |mut ctx| async move {
            let input = ctx.input()?;
            let result =
                spending::acknowledge(ctx.command().await?, ctx.path_key("org")?, input).await?;
            ctx.json(result)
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

async fn products(ctx: Context) -> Result<Response> {
    let result = catalog::list(ctx.snapshot().await?, ctx.path_key("org")?, ctx.page()?).await?;
    ctx.json(result)
}
async fn product(ctx: Context) -> Result<Response> {
    let result = catalog::get(
        ctx.snapshot().await?,
        ctx.path_key("org")?,
        ctx.path_key("id")?,
    )
    .await?;
    ctx.json(result)
}
async fn purchases(ctx: Context) -> Result<Response> {
    let result = orders::list(ctx.snapshot().await?, ctx.path_key("org")?, ctx.page()?).await?;
    ctx.json(result)
}
async fn purchase(ctx: Context) -> Result<Response> {
    let result = orders::get(
        ctx.snapshot().await?,
        ctx.path_key("org")?,
        ctx.path_key("id")?,
    )
    .await?;
    ctx.json(result)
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
