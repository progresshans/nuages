use super::{
    inventory::{Product, STOCK, inventory_editor, inventory_reader, low_stock, shortage},
    manager,
    purchasing::{ORDERS, Purchase},
};
use nuages::prelude::*;
use serde_json::{Value, json};

#[cfg(feature = "report-cache")]
pub(super) const REPORT: &str = "supply.restock";

pub(super) async fn desk(ctx: Context, share_report: bool) -> Result<Response> {
    let page = ctx.page()?;
    // Grants, both totals and the current page reflect the same point in time.
    let mut report = ctx.snapshot().await?;
    if !inventory_reader(report.actor()) {
        return Err(Error::Forbidden);
    }
    let can_edit = inventory_editor(report.actor());
    let (count, stock, pending) = match share_report {
        #[cfg(feature = "report-cache")]
        true => {
            let key = CacheKey::new(REPORT, 1)
                .vary(manager(report.actor()))?
                .shared(std::time::Duration::from_secs(60))?;
            report
                .cached(&key, inventory_reader, async move |reader| {
                    summary(reader, page).await
                })
                .await?
        }
        _ => summary(&mut report, page).await?,
    };
    report.commit().await?;

    let links = ctx.page_links(&stock, "supply.restock", &[], &[])?;
    let items = stock
        .items
        .into_iter()
        .map(|product| {
            let id = product["id"].as_str().ok_or(Error::Internal)?;
            let destination = if can_edit {
                "inventory.admin_items_edit"
            } else {
                "inventory.admin_items_detail"
            };
            let edit = ctx.url_for(destination, &[("id", id)])?;
            Ok(json!({"product":product, "edit":edit, "shortage":shortage(&product)}))
        })
        .collect::<Result<Vec<_>>>()?;
    ctx.template(
        "restock.html",
        json!({
            "items": items, "count": count, "pending": pending,
            "can_edit":can_edit, "number": stock.page, "prev": links.prev, "next": links.next,
            "download": ctx.page_url(stock.page, "inventory.admin_items_page_low", &[], &[])?,
            "csv": ctx.page_url(stock.page, "inventory.admin_items_page_low-csv", &[], &[])?,
            "inventory": ctx.url_for("inventory.admin_items_list", &[])?,
            "purchases": ctx.url_for("purchasing.admin_items_list", &[])?,
            "queue": ctx.url_for_query("purchasing.admin_items_list", &[], &[("status","pending")])?,
            "order": ctx.url_for("purchasing.admin_items_add", &[])?,
        }),
    )
}

// Cache the projected data only. Form tokens, menu links and action permissions
// belong to the current request even if the underlying report is reused.
async fn summary(report: &mut Command, page: u32) -> Result<(i64, Page<Value>, Option<i64>)> {
    let mut products = report.resource::<Product>(STOCK)?.filter(low_stock());
    let count = products.count().await?;
    let stock = products.page(page).await?;
    let pending = if manager(report.actor()) {
        Some(
            report
                .resource::<Purchase>(ORDERS)?
                .filter(Purchase::STATUS.eq("pending".into()))
                .count()
                .await?,
        )
    } else {
        None
    };
    Ok((count, stock, pending))
}
