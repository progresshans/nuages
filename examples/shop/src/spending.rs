//! A buyer's spending by currency. The receipt is historical, while product
//! links point to the current catalog for a possible repeat purchase.
use nuages::{dto, prelude::*};
use serde::{Deserialize, Serialize};

pub use crate::orders::Total;
use crate::{
    catalog::{NamedRef, PAGE_SIZE, membership},
    models::{Line, Organization, Product, Purchase},
    orders::{PurchaseQueries, totals_by_currency},
};

#[derive(Serialize, schemars::JsonSchema)]
pub struct Report {
    pub totals: Vec<Total>,
    pub items: Vec<Expense>,
    pub page: u32,
    pub has_next: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Expense {
    pub id: Key<Purchase>,
    pub currency: String,
    pub rank: dto::PositiveCount,
    pub total_minor: dto::Count,
    pub units: dto::PositiveCount,
    pub products: Vec<NamedRef>,
    pub acknowledged: bool,
}

// Quantities belong to the receipt. The optional product comes from the
// current organization-scoped catalog, never the historical line name.
projection! {
    SpendingLine for Line {
        quantity,
        #[from_query(one = Product)]
        product: Option<NamedRef>,
    }
}

pub async fn report(cmd: &mut Command, org: Key<Organization>, page: u32) -> Result<Report> {
    let member = membership(cmd, org).await?;
    let orders = Purchase::owned_by(member.user).order_by(Purchase::TOTAL_MINOR.desc());
    let totals = totals_by_currency(cmd, &orders).await?;
    let ranked = cmd
        .ranked_page(
            orders
                .project((
                    Purchase::ID,
                    Purchase::TOTAL_MINOR,
                    Purchase::BUYER_ACKNOWLEDGED,
                ))
                .partition_by(Purchase::CURRENCY, Ranking::Rank),
            page,
            PAGE_SIZE,
        )
        .await?;

    let ids: Vec<_> = ranked.items.iter().map(|row| row.value.0).collect();
    let mut items = Vec::with_capacity(ids.len());
    if !ids.is_empty() {
        // Read each line's quantity and current product in the same query.
        // The purchase scope is reapplied to the selected page's keys.
        let lines = Line::select::<SpendingLine>().asc(|line| line.product);
        let mut purchases = cmd.prefetch(&orders, &ids, Line::PURCHASE, &lines).await?;
        for row in ranked.items {
            let (id, amount, acknowledged) = row.value;
            let lines = purchases.remove(&id).ok_or(Error::Storage)?;
            let mut units = 0_i64;
            let mut products = Vec::with_capacity(lines.len());
            for line in lines {
                units = units.checked_add(line.quantity).ok_or(Error::Constraint)?;
                if let Some(product) = line.product {
                    products.push(product);
                }
            }
            if products.is_empty() {
                return Err(Error::Storage);
            }
            items.push(Expense {
                id,
                currency: row.partition,
                rank: dto::PositiveCount::new(row.rank)?,
                total_minor: dto::Count::new(amount)?,
                units: dto::PositiveCount::new(units)?,
                products,
                acknowledged: acknowledged.unwrap_or(false),
            });
        }
    }
    Ok(Report {
        totals,
        items,
        page,
        has_next: ranked.has_next,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    #[schemars(length(min = 1, max = PAGE_SIZE))]
    pub order_ids: Vec<Key<Purchase>>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Acknowledgement {
    pub updated: dto::Count,
}

/// Only the buyer's personal marker changes. No approval, receipt, stock,
/// or audit transition is implied by checking an expense off the list.
pub async fn acknowledge(
    mut cmd: Command,
    org: Key<Organization>,
    selection: Selection,
) -> Result<Acknowledgement> {
    let member = membership(&mut cmd, org).await?;
    if selection.order_ids.is_empty() || selection.order_ids.len() > PAGE_SIZE as usize {
        return Err(Error::field("order_ids", "select_one_page"));
    }
    let unchecked = Purchase::owned_by(member.user)
        .filter(Purchase::ID.is_in(selection.order_ids))
        .unacknowledged();
    let updated = cmd
        .update_where(
            &unchecked,
            vec![Purchase::BUYER_ACKNOWLEDGED.set(Some(true))],
        )
        .await?;
    let updated = dto::Count::new(updated)?;
    cmd.commit().await?;
    Ok(Acknowledgement { updated })
}
