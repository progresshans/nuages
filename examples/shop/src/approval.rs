//! The queue and monthly report exclude buyer identities. Only the ranking
//! groups approvals by buyer key. None of these endpoints exposes receipts.
use nuages::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    catalog::{PAGE_SIZE, membership},
    models::{Membership, Organization, Purchase},
    orders::{Total, totals_by_currency},
};

const APPROVER: &str = "approver";

struct Reviewer {
    user: Ref<User>,
    approver: bool,
}

impl Reviewer {
    async fn check(cmd: &mut Command, org: Key<Organization>) -> Result<Self> {
        let member = membership(cmd, org).await?;
        let approver = match member.approval_role.as_deref() {
            Some(APPROVER) => true,
            Some("viewer") => false,
            _ => return Err(Error::NotFound),
        };
        Ok(Self {
            user: member.user,
            approver,
        })
    }

    fn allowed(&self, order: &Purchase) -> bool {
        self.approver && self.user != order.buyer
    }

    fn review(&self, order: &Purchase) -> Result<Review> {
        let approved = order.approved_by.is_some();
        // A public comparison value, never a grant. Bind it to the exact
        // organization, order, amount, currency and state the reviewer saw.
        let snapshot = serde_json::to_vec(&(
            order.organization.id(),
            order.id,
            &order.currency,
            order.total_minor,
            approved,
        ))?;
        Ok(Review {
            id: order.id,
            organization_id: order.organization.id(),
            currency: order.currency.clone(),
            total_minor: order.total_minor.to_string(),
            approved,
            can_approve: !approved && self.allowed(order),
            approval_version: hex::encode(Sha256::digest(snapshot)),
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Review {
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub id: Key<Purchase>,
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub organization_id: Key<Organization>,
    pub currency: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub total_minor: String,
    pub approved: bool,
    pub can_approve: bool,
    #[schemars(regex(pattern = "^[0-9a-f]{64}$"))]
    pub approval_version: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Queue {
    pub items: Vec<Review>,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub pending_count: String,
    pub page: u32,
    pub has_next: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BuyerTotals {
    pub items: Vec<BuyerTotal>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BuyerTotal {
    pub currency: String,
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub buyer_id: Key<User>,
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub orders: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub total_minor: String,
}

async fn approved_orders(cmd: &mut Command, org: Key<Organization>) -> Result<Query<Purchase>> {
    if !Reviewer::check(cmd, org).await?.approver {
        return Err(Error::NotFound);
    }
    Ok(Purchase::filter(|p| p.approved_by.is_not_null()))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct MonthlySales {
    #[schemars(regex(pattern = "^[0-9]{4}-(0[1-9]|1[0-2])$"))]
    pub month: String,
    pub time_zone: String,
    /// All undated approvals in this organization, outside every month's totals.
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub undated_orders: String,
    pub items: Vec<Total>,
}

/// Month of approval in the requested IANA zone, not the time of checkout.
pub async fn monthly_sales(
    mut cmd: Command,
    org: Key<Organization>,
    month: &str,
    time_zone: &str,
) -> Result<MonthlySales> {
    let approved = approved_orders(&mut cmd, org).await?;
    let first: Date = format!("{month}-01").parse()?;
    let at = Purchase::APPROVED_AT;
    let selected = approved.refine(at.in_local_month(first, time_zone)?);
    let items = totals_by_currency(&mut cmd, &selected).await?;
    let undated = cmd.count(&approved.filter(at.is_null())).await?;
    cmd.commit().await?;
    Ok(MonthlySales {
        month: month.to_owned(),
        time_zone: time_zone.to_owned(),
        undated_orders: undated.to_string(),
        items,
    })
}

/// Count each approved purchase once, independently of how many products
/// it contains. A tie for tenth place goes to the smaller buyer key.
pub async fn top_buyers(mut cmd: Command, org: Key<Organization>) -> Result<BuyerTotals> {
    let approved = approved_orders(&mut cmd, org).await?;
    let p = Purchase::cols();
    let total = p.total_minor.sum().named("total");
    let groups = approved
        .group_by((p.currency, p.buyer))
        .order_by(total.desc())
        .top_per(p.currency, 10);
    let rows = cmd.grouped(groups, (p.id.count(), total)).await?;
    let items = rows
        .into_iter()
        .map(|((currency, buyer), (orders, amount))| {
            Ok(BuyerTotal {
                currency,
                buyer_id: buyer.id(),
                orders: orders.to_string(),
                total_minor: amount.ok_or(Error::Storage)?.to_string(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    cmd.commit().await?;
    Ok(BuyerTotals { items })
}

pub async fn pending(mut cmd: Command, org: Key<Organization>, page: u32) -> Result<Queue> {
    let reviewer = Reviewer::check(&mut cmd, org).await?;
    let query = Query::new(Purchase::APPROVED_BY.is_null()).order_by(Purchase::ID.asc());
    let count = cmd.count(&query).await?;
    let rows = cmd.page(&query, page, PAGE_SIZE).await?;
    let items = rows
        .items
        .iter()
        .map(|order| reviewer.review(order))
        .collect::<Result<_>>()?;
    cmd.commit().await?;
    Ok(Queue {
        items,
        pending_count: count.to_string(),
        page,
        has_next: rows.has_next,
    })
}

pub async fn get(mut cmd: Command, org: Key<Organization>, id: Key<Purchase>) -> Result<Review> {
    let reviewer = Reviewer::check(&mut cmd, org).await?;
    let order = cmd.get(&Query::new(Filter::all()), id).await?;
    let review = reviewer.review(&order)?;
    cmd.commit().await?;
    Ok(review)
}

/// Stage a one-way approval. The caller owns the command and commits after
/// all required effects have succeeded. Recheck the actor's role under lock
/// before comparing versions, even on an apparent retry.
pub async fn approve(
    cmd: &mut Command,
    org: Key<Organization>,
    id: Key<Purchase>,
    expected: &str,
) -> Result<Review> {
    let reviewer = Reviewer::check(cmd, org).await?;
    let order = cmd.lock(&Query::new(Filter::all()), id).await?;
    if !reviewer.allowed(&order) {
        return Err(Error::Forbidden);
    }
    if expected != reviewer.review(&order)?.approval_version {
        return Err(Error::StaleVersion);
    }
    if order.approved_by.is_some() {
        return Err(Error::Conflict("already_approved"));
    }
    let saved = cmd
        .update(
            &Query::new(Purchase::APPROVED_BY.is_null()),
            id,
            None,
            vec![
                Purchase::APPROVED_BY.set(Some(reviewer.user)),
                Purchase::APPROVED_AT.set(Some(UtcDateTime::now()?)),
            ],
        )
        .await?;
    // Order placement and approval are the two audited events. The buyer's
    // personal spending marker changes neither event nor the approval version.
    cmd.record(
        id,
        "shop.order_approved",
        &["approved_by", "approved_at"],
        2,
        true,
    )
    .await?;
    reviewer.review(&saved)
}

/// Trusted demo setup only. Never update or reactivate an existing membership.
pub async fn seed_approver(app: &Application, username: &str) -> Result<Key<Organization>> {
    let user = app
        .auth()?
        .find_user(username)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let mut cmd = app.command(user).await?;
    let org = cmd
        .lock_one(&Query::new(Organization::SLUG.eq("demo".into())))
        .await?;
    cmd.scope(org.id)?;
    cmd.insert::<Membership>(vec![
        Membership::USER.set(Ref::new(user)),
        Membership::APPROVAL_ROLE.set(Some(APPROVER.into())),
    ])
    .await?;
    cmd.commit().await?;
    Ok(org.id)
}
