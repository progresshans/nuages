//! A buyer's spending by currency. The receipt is historical, while product
//! links point to the current catalog for a possible repeat purchase.
use std::collections::HashMap;

use nuages::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{NamedRef, PAGE_SIZE, membership},
    models::{Line, Organization, Product, Purchase},
    orders::owned_by,
};

#[derive(Serialize, schemars::JsonSchema)]
pub struct Report {
    pub totals: Vec<Total>,
    pub items: Vec<Expense>,
    pub page: u32,
    pub has_next: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Total {
    pub currency: String,
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub orders: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub total_minor: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Expense {
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub id: Key<Purchase>,
    pub currency: String,
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub rank: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub total_minor: String,
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub units: String,
    pub products: Vec<NamedRef>,
    pub acknowledged: bool,
}

pub async fn report(mut cmd: Command, org: Key<Organization>, page: u32) -> Result<Report> {
    let member = membership(&mut cmd, org).await?;
    let orders = owned_by(member.user).order_by(Purchase::TOTAL_MINOR.desc());
    // Reduce the orders themselves. Equal amounts count separately, and a
    // purchase with several products contributes its amount only once.
    let totals = cmd
        .grouped(
            orders.group_by(Purchase::CURRENCY),
            (Purchase::ID.count(), Purchase::TOTAL_MINOR.sum()),
        )
        .await?
        .into_iter()
        .map(|(currency, (count, amount))| {
            Ok(Total {
                currency,
                orders: count.to_string(),
                total_minor: amount.ok_or(Error::Storage)?.to_string(),
            })
        })
        .collect::<Result<_>>()?;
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
        // Limit the independent line totals and product links to this page.
        // Reapply ownership on both queries and preserve the window's order.
        let selected = orders
            .clone()
            .filter(Purchase::ID.is_in(ids.iter().copied()));
        let lines = Query::new(Filter::all());
        let mut units: HashMap<_, _> = cmd
            .annotate_page(
                selected.project(Purchase::ID),
                lines.related_measure(Line::PURCHASE, Line::QUANTITY.sum()),
                1,
                PAGE_SIZE,
            )
            .await?
            .items
            .into_iter()
            .collect();
        let catalog = Query::new(Filter::all()).order_by(Product::ID.asc());
        let mut links = cmd
            .prefetch_through(
                &orders,
                &ids,
                &lines,
                Line::PURCHASE,
                Line::PRODUCT,
                catalog.project((Product::ID, Product::NAME)),
            )
            .await?;
        for row in ranked.items {
            let (id, amount, acknowledged) = row.value;
            let products = links
                .remove(&id)
                .ok_or(Error::Storage)?
                .into_iter()
                .map(|(key, name)| NamedRef {
                    id: key.to_string(),
                    name,
                })
                .collect();
            items.push(Expense {
                id,
                currency: row.partition,
                rank: row.rank.to_string(),
                total_minor: amount.to_string(),
                units: units
                    .remove(&id)
                    .flatten()
                    .ok_or(Error::Storage)?
                    .to_string(),
                products,
                acknowledged: acknowledged.unwrap_or(false),
            });
        }
    }
    cmd.commit().await?;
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
    #[schemars(
        with = "Vec<String>",
        length(min = 1, max = PAGE_SIZE),
        inner(regex(pattern = "^[1-9][0-9]*$"))
    )]
    pub order_ids: Vec<Key<Purchase>>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Acknowledgement {
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub updated: String,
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
    let unchecked = owned_by(member.user)
        .filter(Purchase::ID.is_in(selection.order_ids))
        .filter(
            Purchase::BUYER_ACKNOWLEDGED
                .is_null()
                .or(Purchase::BUYER_ACKNOWLEDGED.eq(Some(false))),
        );
    let updated = cmd
        .update_where(
            &unchecked,
            vec![Purchase::BUYER_ACKNOWLEDGED.set(Some(true))],
        )
        .await?;
    cmd.commit().await?;
    Ok(Acknowledgement {
        updated: updated.to_string(),
    })
}
