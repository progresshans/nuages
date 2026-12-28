//! One input contract for the browser, JSON and the data part of image uploads.
use crate::{
    catalog,
    models::{Line, Purchase},
    orders::{self, PlaceOrder, Receipt},
};
use nuages::{dto, prelude::*};

fn order_input() -> Form {
    let line = Form::new()
        .field(
            Input::positive_i64("product_id")
                .label("상품 ID")
                .required(),
        )
        .field(Input::for_value(Line::QUANTITY).required());
    Form::new()
        .field(Input::text("idempotency_key").label("주문 요청 번호")
            .help("새 주문마다 다른 번호를 쓰세요. 같은 주문을 다시 보낼 때는 같은 번호를 사용하세요.")
            .non_blank().required())
        .formset(FormSet::new("lines", line).label("주문 상품").min_rows(1).extra(3))
}

pub(super) fn register(app: App) -> App {
    let form = order_input();

    #[cfg(feature = "html")]
    let app = html::pages(app, form.clone());
    app.route(Route::create_with(
        "shop.place",
        "/api/organizations/{org}/orders/",
        form.clone(),
        |ctx, input| async move {
            let (receipt, created) = reserve(&ctx, input).await?;
            Ok(if created {
                dto::Creation::Created(receipt)
            } else {
                dto::Creation::Replayed(receipt)
            })
        },
    ))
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

pub(crate) fn requests(app: App) -> App {
    app.route(Route::accept_with(
        "shop.request_order",
        "/api/organizations/{org}/order-requests/",
        order_input(),
        request_order,
    ))
    .route(
        Route::get_typed(
            "shop.order_progress",
            "/api/organizations/{org}/order-requests/{id}/",
            progress,
        )
        .conditional(),
    )
}

#[derive(serde::Serialize, schemars::JsonSchema)]
struct Submission {
    id: Key<Purchase>,
    status_url: String,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
struct Progress {
    id: Key<Purchase>,
    approved: bool,
}

// A purchaser can request approval without downloading every line of a
// receipt. The existing command reserves stock and creates the pending
// purchase before we issue a monitor link. Only a reviewer may approve it.
async fn request_order(ctx: Context, input: PlaceOrder) -> Result<dto::Acceptance<Submission>> {
    let (receipt, created) = reserve(&ctx, input).await?;
    let submission = Submission {
        id: receipt.id,
        status_url: ctx.url_for(
            "shop.order_progress",
            &[
                ("org", &receipt.organization_id.to_string()),
                ("id", &receipt.id.to_string()),
            ],
        )?,
    };
    Ok(if created {
        dto::Acceptance::Accepted(submission)
    } else {
        dto::Acceptance::Replayed(submission)
    })
}

async fn progress(ctx: Context) -> Result<Progress> {
    let mut cmd = ctx.snapshot().await?;
    let member = catalog::membership(&mut cmd, ctx.path_key("org")?).await?;
    let purchase = cmd
        .get(&Purchase::owned_by(member.user), ctx.path_key("id")?)
        .await?;
    cmd.commit().await?;
    Ok(Progress {
        id: purchase.id,
        approved: purchase.approved_by.is_some(),
    })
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
