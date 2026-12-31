//! Read only the products and pending counts used on the manager's screen.
use super::{
    inventory::Product,
    purchasing::{ORDERS, Purchase, Status},
};
use nuages::prelude::*;
use serde::Serialize;

#[derive(Serialize)]
struct Line {
    id: Key<Product>,
    name: String,
    pending: i64,
    detail: String,
}

#[derive(Serialize)]
struct Demand {
    items: Vec<Line>,
    number: u32,
    links: PageLinks,
    inventory: String,
}

pub(super) async fn page(view: ListView<Product>) -> Result<Response> {
    let pending = ResourceHandle::<Purchase>::new(ORDERS)
        .count_by(Purchase::PRODUCT)
        .filter(|order| order.status.eq(Status::Pending));
    let products = view
        .objects()
        .rank_by_count(pending, |p| (p.id, p.name), view.page()?)
        .await?;
    let links = view.page_links(&products, "inventory.admin_items_page_demand", &[], &[])?;
    let rows = products.try_map(|((id, name), pending)| {
        let detail = view.url_for("inventory.admin_items_detail", &[("id", &id.to_string())])?;
        Ok::<_, Error>(Line {
            id,
            name,
            pending,
            detail,
        })
    })?;
    view.template(
        "demand.html",
        Demand {
            items: rows.items,
            number: rows.page,
            links,
            inventory: view.url_for("inventory.admin_items_list", &[])?,
        },
    )
}
