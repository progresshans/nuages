//! One input contract for the browser, JSON and the data part of image uploads.
use crate::orders::{self, PlaceOrder, Receipt};
use nuages::{dto, prelude::*};

pub(super) fn register(app: App) -> App {
    let line = Form::new()
        .field(
            Input::positive_i64("product_id")
                .label("상품 ID")
                .required(),
        )
        .field(Input::positive_i64("quantity").label("수량").required());
    let form = Form::new()
        .field(Input::text("idempotency_key").label("주문 요청 번호")
            .help("새 주문마다 다른 번호를 쓰세요. 같은 주문을 다시 보낼 때는 같은 번호를 사용하세요.")
            .non_blank().required())
        .formset(FormSet::new("lines", line).label("주문 상품").min_rows(1).extra(3));

    #[cfg(feature = "html")]
    let app = html::pages(app, form.clone());
    app.route(
        Route::post(
            "shop.place",
            "/api/organizations/{org}/orders/",
            form.clone(),
            dto::response::<Receipt>,
            |mut ctx| async move {
                let input = ctx.input()?;
                let (receipt, created) = reserve(&ctx, input).await?;
                Response::json(if created { 201 } else { 200 }, receipt)
            },
        )
        .created(),
    )
    .route(
        Route::post(
            "shop.place_with_image",
            "/api/organizations/{org}/orders/with-image/",
            form,
            dto::response::<Receipt>,
            image,
        )
        .created()
        .with_image(),
    )
}

// The command combines duplicate items and checks the sum, inventory and
// current membership on every attempt, including submissions outside HTTP.
async fn reserve(ctx: &Context, input: PlaceOrder) -> Result<(Receipt, bool)> {
    let org = ctx.path_key("org")?;
    ctx.retry_command(TransactionRetry::max_retries(2), async move |cmd| {
        orders::reserve(cmd, org, &input, None).await
    })
    .await
}

async fn image(mut ctx: Context) -> Result<Response> {
    let org = ctx.path_key("org")?;
    let input = ctx.input()?;
    orders::authorize_upload(ctx.command().await?, org).await?;
    // Finish upload I/O before taking a write lock. A staged file can only
    // be consumed once. A client retry supplies the same key and bytes.
    let file = ctx.stage_image().await?;
    let (receipt, created) = orders::place(ctx.command().await?, org, input, Some(file)).await?;
    Response::json(if created { 201 } else { 200 }, receipt)
}

#[cfg(feature = "html")]
mod html {
    use super::*;

    pub(super) fn pages(app: App, form: Form) -> App {
        app.form(
            FormView::new("shop.checkout", form, dto::response::<Receipt>, submit)
                .page("/organizations/{org}/orders/new/", "상품 주문"),
        )
        .template("receipt.html", include_str!("receipt.html"))
        .route(Route::page(
            "shop.receipt",
            "/organizations/{org}/orders/{id}/",
            detail,
        ))
    }

    async fn submit(ctx: Context, values: Values) -> Result<Response> {
        let (receipt, _) = reserve(&ctx, values.into_typed()?).await?;
        Response::redirect(&ctx.url_for(
            "shop.receipt",
            &[
                ("org", &receipt.organization_id.to_string()),
                ("id", &receipt.id.to_string()),
            ],
        )?)
    }

    async fn detail(ctx: Context) -> Result<Response> {
        let receipt = orders::get(
            ctx.snapshot().await?,
            ctx.path_key("org")?,
            ctx.path_key("id")?,
        )
        .await?;
        ctx.template("receipt.html", receipt)
    }
}
