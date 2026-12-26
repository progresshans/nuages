//! Route declarations, response schemas and handlers in one application.
mod approvals;

use crate::{
    catalog::{self, List, ProductView},
    orders::{self, PlaceOrder, Receipt},
    spending,
};
use nuages::prelude::*;
use schemars::{JsonSchema, generate::SchemaSettings};
use serde_json::Value;

fn schema<T: JsonSchema>() -> Value {
    let mut options = SchemaSettings::draft2020_12();
    options.inline_subschemas = true;
    options.meta_schema = None;
    options
        .into_generator()
        .into_root_schema_for::<T>()
        .to_value()
}

pub fn register(app: App) -> App {
    let app = approvals::register(app);
    app.route(
        Route::get(
            "shop.products",
            "/api/organizations/{org}/products/",
            schema::<List<ProductView>>,
            products,
        )
        .paged(),
    )
    .route(Route::get(
        "shop.product",
        "/api/organizations/{org}/products/{id}/",
        schema::<ProductView>,
        product,
    ))
    .route(
        Route::get(
            "shop.orders",
            "/api/organizations/{org}/orders/",
            schema::<List<Receipt>>,
            purchases,
        )
        .paged(),
    )
    .route(Route::get(
        "shop.order",
        "/api/organizations/{org}/orders/{id}/",
        schema::<Receipt>,
        purchase,
    ))
    .route(
        Route::post(
            "shop.place",
            "/api/organizations/{org}/orders/",
            schema::<PlaceOrder>,
            schema::<Receipt>,
            |ctx| place(ctx, false),
        )
        .created(),
    )
    .route(
        Route::post(
            "shop.place_with_image",
            "/api/organizations/{org}/orders/with-image/",
            schema::<PlaceOrder>,
            schema::<Receipt>,
            |ctx| place(ctx, true),
        )
        .created()
        .with_image(),
    )
    .route(
        Route::get(
            "shop.spending",
            "/api/organizations/{org}/spending/",
            schema::<spending::Report>,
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
        schema::<spending::Selection>,
        schema::<spending::Acknowledgement>,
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
async fn place(mut ctx: Context, with_image: bool) -> Result<Response> {
    let org = ctx.path_key("org")?;
    let input = ctx.input::<PlaceOrder>()?;
    // Complete upload I/O and image transformation before taking a write lock.
    let (receipt, created) = if with_image {
        orders::authorize_upload(ctx.command().await?, org).await?;
        let file = ctx.stage_image().await?;
        // A staged upload is consumed once. An application retry must use
        // the original idempotency key and supply the same bytes again.
        orders::place(ctx.command().await?, org, input, Some(file)).await?
    } else {
        ctx.retry_command(Retry::new(2), async move |cmd| {
            orders::reserve(cmd, org, &input, None).await
        })
        .await?
    };
    Response::json(if created { 201 } else { 200 }, receipt)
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
