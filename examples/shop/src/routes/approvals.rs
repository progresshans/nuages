use crate::approval::{self, Queue, Review};
use nuages::{dto, prelude::*};

const API: &str = "/api/organizations/{org}/orders/{id}/approval/";

pub(super) fn register(app: App) -> App {
    let app = app
        .route(
            Route::get(
                "shop.pending",
                "/api/organizations/{org}/approvals/",
                dto::response::<Queue>,
                |ctx| async move { ctx.json(pending(&ctx).await?) },
            )
            .paged(),
        )
        .route(Route::get(
            "shop.top_buyers",
            "/api/organizations/{org}/approvals/top-buyers/",
            dto::response::<approval::BuyerTotals>,
            |ctx| async move {
                let report =
                    approval::top_buyers(ctx.snapshot().await?, ctx.path_key("org")?).await?;
                ctx.json(report)
            },
        ))
        .route(
            Route::get(
                "shop.monthly_sales",
                "/api/organizations/{org}/approvals/monthly-sales/",
                dto::response::<approval::MonthlySales>,
                |ctx| async move {
                    let month = ctx.query::<&str>("month")?.ok_or(Error::Invalid("month"))?;
                    let zone = ctx
                        .query::<&str>("time_zone")?
                        .ok_or(Error::Invalid("time_zone"))?;
                    let report = approval::monthly_sales(
                        ctx.snapshot().await?,
                        ctx.path_key("org")?,
                        month,
                        zone,
                    )
                    .await?;
                    ctx.json(report)
                },
            )
            .query(QueryParam::text("month").required())
            .query(QueryParam::text("time_zone").required()),
        )
        .route(Route::get(
            "shop.review",
            API,
            dto::response::<Review>,
            |ctx| async move { ctx.json(review(&ctx).await?) },
        ));
    let form = Form::new().field(Input::text("approval_version").required().max_len(64));
    let action = FormView::new("shop.approve", form, dto::response::<Review>, submit).api(API);
    #[cfg(feature = "html")]
    let (app, action) = html::pages(app, action);
    app.form(action)
}

async fn pending(ctx: &Context) -> Result<Queue> {
    approval::pending(ctx.snapshot().await?, ctx.path_key("org")?, ctx.page()?).await
}

async fn review(ctx: &Context) -> Result<Review> {
    approval::get(
        ctx.snapshot().await?,
        ctx.path_key("org")?,
        ctx.path_key("id")?,
    )
    .await
}

async fn submit(ctx: Context, input: Values) -> Result<Response> {
    let mut cmd = ctx.command().await?;
    let saved = approval::approve(
        &mut cmd,
        ctx.path_key("org")?,
        ctx.path_key("id")?,
        input.text("approval_version")?,
    )
    .await?;
    #[cfg(feature = "html")]
    let response = if ctx.is_form() {
        Response::redirect(&html::detail_url(&ctx, &saved)?)?
    } else {
        ctx.json(saved)?
    };
    #[cfg(not(feature = "html"))]
    let response = ctx.json(saved)?;
    cmd.commit().await?;
    Ok(response)
}

#[cfg(feature = "html")]
mod html {
    use super::*;
    use serde_json::json;

    const DETAIL: &str = "/organizations/{org}/orders/{id}/approval/";

    pub(super) fn pages(app: App, action: FormView) -> (App, FormView) {
        let app = app
            .template("approvals.html", include_str!("approvals.html"))
            .template("review.html", include_str!("review.html"))
            .route(Route::page("shop.queue", "/organizations/{org}/approvals/", queue).paged())
            .route(Route::page("shop.review_page", DETAIL, detail));
        (app, action.submit_at(DETAIL))
    }

    pub(super) fn detail_url(ctx: &Context, item: &Review) -> Result<String> {
        ctx.url_for(
            "shop.review_page",
            &[
                ("org", &item.organization_id.to_string()),
                ("id", &item.id.to_string()),
            ],
        )
    }

    async fn queue(ctx: Context) -> Result<Response> {
        let rows = pending(&ctx).await?;
        let org = ctx.param("org")?;
        let link = |page: u32| {
            ctx.url_for_query(
                "shop.queue",
                &[("org", org)],
                &[("page", &page.to_string())],
            )
        };
        let prev = (rows.page > 1).then(|| link(rows.page - 1)).transpose()?;
        let next = rows
            .has_next
            .then(|| link(rows.page.checked_add(1).ok_or(Error::Storage)?))
            .transpose()?;
        let items = rows
            .items
            .iter()
            .map(|item| Ok(json!({"order":item, "url":detail_url(&ctx, item)?})))
            .collect::<Result<Vec<_>>>()?;
        ctx.template(
            "approvals.html",
            json!({
                "items":items, "org":org, "count":rows.pending_count,
                "number":rows.page, "prev":prev, "next":next,
            }),
        )
    }

    async fn detail(ctx: Context) -> Result<Response> {
        let item = review(&ctx).await?;
        let queue = ctx.url_for("shop.queue", &[("org", &item.organization_id.to_string())])?;
        ctx.template(
            "review.html",
            json!({
                "queue":queue, "action":detail_url(&ctx, &item)?, "order":item,
            }),
        )
    }
}
