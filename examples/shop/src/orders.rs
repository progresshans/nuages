//! A single authorized command owns stock, purchase, lines, the optional
//! attachment, audit and notification. An idempotent replay only reads them.
use std::collections::{BTreeMap, HashMap};

use nuages::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    catalog::{List, PAGE_SIZE, membership},
    models::{Line, Membership, Organization, Product, Purchase},
};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaceOrder {
    #[schemars(length(min = 1))]
    pub idempotency_key: String,
    #[schemars(length(min = 1))]
    pub lines: Vec<RequestedLine>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestedLine {
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub product_id: Key<Product>,
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub quantity: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Receipt {
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub id: Key<Purchase>,
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub organization_id: Key<Organization>,
    pub currency: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub total_minor: String,
    pub has_image: bool,
    pub lines: Vec<ReceiptLine>,
}

#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct ReceiptLine {
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub product_id: Key<Product>,
    pub code: String,
    pub name: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub unit_price_minor: String,
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub quantity: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub subtotal_minor: String,
}

struct Intent {
    key_hash: String,
    request_hash: String,
    quantities: BTreeMap<i64, i64>,
}

impl PlaceOrder {
    fn normalize(&self, image: Option<&StagedImage>) -> Result<Intent> {
        let key = self.idempotency_key.as_str();
        if key.is_empty() || key.trim() != key || key.chars().any(char::is_control) {
            return Err(Error::field("idempotency_key", "invalid_key"));
        }
        if self.lines.is_empty() {
            return Err(Error::field("lines", "required"));
        }
        // One line per product. A stable key order is also our stock lock
        // order, even when competing clients send their carts in reverse.
        let mut quantities = BTreeMap::<i64, i64>::new();
        for (index, line) in self.lines.iter().enumerate() {
            let invalid = || {
                let mut field = FieldError::new("lines", "invalid_quantity");
                field.path.extend([index.to_string(), "quantity".into()]);
                Error::Validation(vec![field])
            };
            if line.quantity.starts_with('0') || !line.quantity.bytes().all(|c| c.is_ascii_digit())
            {
                return Err(invalid());
            }
            let quantity = line.quantity.parse::<i64>().map_err(|_| invalid())?;
            let count = quantities.entry(line.product_id.get()).or_default();
            *count = count.checked_add(quantity).ok_or_else(invalid)?;
        }
        let normalized = serde_json::to_vec(&(&quantities, image.map(StagedImage::digest)))?;
        Ok(Intent {
            key_hash: hex::encode(Sha256::digest(key.as_bytes())),
            request_hash: hex::encode(Sha256::digest(normalized)),
            quantities,
        })
    }
}

pub(crate) fn owned_by(buyer: Ref<User>) -> Query<Purchase> {
    Query::new(Purchase::BUYER.eq(buyer))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Total {
    pub currency: String,
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub orders: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub total_minor: String,
}

/// Aggregate the caller's authorized purchases directly. A purchase with
/// multiple products counts once, and equal amounts count separately.
pub(crate) async fn totals_by_currency(
    cmd: &mut Command,
    orders: &Query<Purchase>,
) -> Result<Vec<Total>> {
    let p = Purchase::cols();
    cmd.grouped(
        orders.group_by(p.currency),
        (p.id.count(), p.total_minor.sum()),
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
    .collect()
}

fn valid_currency(code: &str) -> bool {
    code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase())
}

async fn buyer(cmd: &mut Command, org: Key<Organization>) -> Result<Membership> {
    let member = membership(cmd, org).await?;
    if !member.can_order {
        return Err(Error::Forbidden);
    }
    Ok(member)
}

/// Close the preflight transaction before transforming or storing an image.
/// The actual order repeats this authorization under its own membership lock.
pub async fn authorize_upload(mut cmd: Command, org: Key<Organization>) -> Result<()> {
    buyer(&mut cmd, org).await?;
    cmd.commit().await
}

/// The boolean distinguishes a fresh creation from a successful replay.
pub async fn place(
    mut cmd: Command,
    org: Key<Organization>,
    input: PlaceOrder,
    image: Option<StagedImage>,
) -> Result<(Receipt, bool)> {
    let outcome = reserve(&mut cmd, org, &input, image).await?;
    cmd.commit().await?;
    Ok(outcome)
}

/// A command attempt owns every database effect. Validate the actor and
/// recompute prices from freshly locked rows each time the caller retries.
pub(crate) async fn reserve(
    cmd: &mut Command,
    org: Key<Organization>,
    input: &PlaceOrder,
    image: Option<StagedImage>,
) -> Result<(Receipt, bool)> {
    let member = buyer(cmd, org).await?;
    let intent = input.normalize(image.as_ref())?;
    // The membership lock serializes requests by this buyer in this org.
    // The unique constraint independently protects the persisted receipt.
    let previous = owned_by(member.user).filter_with(|p| p.key_hash.eq(intent.key_hash.clone()));
    if let Some(order) = cmd.first(&previous).await? {
        if order.request_hash != intent.request_hash {
            return Err(Error::Conflict("idempotency_conflict"));
        }
        let receipt = read_receipt(cmd, order).await?;
        return Ok((receipt, false));
    }

    // Normalization deduplicates and sorts the keys before taking any
    // product locks. Validate every locked snapshot before the stock write.
    let products = Query::<Product>::new(Filter::all());
    let keys = intent
        .quantities
        .keys()
        .copied()
        .map(Key::<Product>::new)
        .collect::<Result<Vec<_>>>()?;
    let locked = cmd.lock_many(&products, &keys).await?;
    if locked.len() != keys.len() {
        return Err(Error::Storage);
    }
    let currency = locked.first().ok_or(Error::Storage)?.currency.clone();
    let mut stocks = Vec::with_capacity(keys.len());
    let mut total = 0_i64;
    for (product, (&id, &quantity)) in locked.iter().zip(&intent.quantities) {
        if product.id.get() != id || product.organization.id() != org {
            return Err(Error::Storage);
        }
        if product.stock < quantity {
            return Err(Error::Conflict("insufficient_stock"));
        }
        if !valid_currency(&product.currency) || product.currency != currency {
            return Err(Error::Conflict("currency_mismatch"));
        }
        total = product
            .price_minor
            .checked_mul(quantity)
            .and_then(|amount| total.checked_add(amount))
            .ok_or(Error::Conflict("amount_overflow"))?;
        stocks.push((product.id, product.stock - quantity));
    }
    if cmd.set_many(&products, Product::STOCK, stocks).await? != keys.len() {
        return Err(Error::Storage);
    }

    let purchase = cmd
        .insert::<Purchase>(vec![
            Purchase::BUYER.set(member.user),
            Purchase::KEY_HASH.set(intent.key_hash),
            Purchase::REQUEST_HASH.set(intent.request_hash),
            Purchase::CURRENCY.set(currency),
            Purchase::TOTAL_MINOR.set(total),
            Purchase::HAS_IMAGE.set(image.is_some()),
        ])
        .await?;
    let mut rows = locked
        .into_iter()
        .zip(intent.quantities.into_values())
        .map(|(product, quantity)| {
            vec![
                Line::PURCHASE.set(Ref::new(purchase.id)),
                Line::PRODUCT.set(Ref::new(product.id)),
                Line::CODE.set(product.code),
                Line::NAME.set(product.name),
                Line::CURRENCY.set(product.currency),
                Line::UNIT_PRICE_MINOR.set(product.price_minor),
                Line::QUANTITY.set(quantity),
            ]
        })
        .collect::<Vec<_>>();

    // A single insert already returns its stored row. For a batch, read all
    // snapshots by the new purchase key, never infer generated line IDs.
    let receipt = if rows.len() == 1 {
        let line = cmd
            .insert::<Line>(rows.pop().ok_or(Error::Storage)?)
            .await?;
        receipt(purchase, vec![line])?
    } else {
        if cmd.insert_many::<Line>(rows).await? != keys.len() {
            return Err(Error::Storage);
        }
        read_receipt(cmd, purchase).await?
    };
    if !receipt.lines.iter().map(|line| line.product_id).eq(keys) {
        return Err(Error::Storage);
    }
    let mut changed = vec!["buyer", "currency", "total_minor", "lines", "stock"];
    if let Some(image) = image {
        cmd.attach(receipt.id, image).await?;
        changed.push("image");
    }
    cmd.record(receipt.id, "shop.order_placed", &changed, 1, true)
        .await?;
    Ok((receipt, true))
}

/// Recompute solely from immutable line snapshots. A mismatched or incomplete
/// record is a storage error and must never be returned as a valid receipt.
fn receipt(purchase: Purchase, mut lines: Vec<Line>) -> Result<Receipt> {
    if lines.is_empty() || !valid_currency(&purchase.currency) {
        return Err(Error::Storage);
    }
    lines.sort_unstable_by_key(|line| line.product.id().get());
    let mut total = 0_i64;
    let mut items = Vec::with_capacity(lines.len());
    for line in lines {
        if line.purchase.id() != purchase.id
            || line.organization != purchase.organization
            || line.currency != purchase.currency
            || line.quantity < 1
            || line.unit_price_minor < 0
        {
            return Err(Error::Storage);
        }
        let subtotal = line
            .unit_price_minor
            .checked_mul(line.quantity)
            .ok_or(Error::Storage)?;
        total = total.checked_add(subtotal).ok_or(Error::Storage)?;
        items.push(ReceiptLine {
            product_id: line.product.id(),
            code: line.code,
            name: line.name,
            unit_price_minor: line.unit_price_minor.to_string(),
            quantity: line.quantity.to_string(),
            subtotal_minor: subtotal.to_string(),
        });
    }
    if total != purchase.total_minor {
        return Err(Error::Storage);
    }
    Ok(Receipt {
        id: purchase.id,
        organization_id: purchase.organization.id(),
        currency: purchase.currency,
        total_minor: total.to_string(),
        has_image: purchase.has_image,
        lines: items,
    })
}

async fn read_receipt(cmd: &mut Command, order: Purchase) -> Result<Receipt> {
    let query = Query::new(Line::PURCHASE.belongs_to(order.id));
    receipt(order, cmd.all(&query).await?)
}

pub async fn get(mut cmd: Command, org: Key<Organization>, id: Key<Purchase>) -> Result<Receipt> {
    let member = membership(&mut cmd, org).await?;
    let order = cmd.get(&owned_by(member.user), id).await?;
    let receipt = read_receipt(&mut cmd, order).await?;
    cmd.commit().await?;
    Ok(receipt)
}

pub async fn list(mut cmd: Command, org: Key<Organization>, page: u32) -> Result<List<Receipt>> {
    let member = membership(&mut cmd, org).await?;
    let query = owned_by(member.user).desc(|p| p.id);
    let purchases = cmd.page(&query, page, PAGE_SIZE).await?;
    let mut grouped = HashMap::<Key<Purchase>, Vec<Line>>::new();
    if !purchases.items.is_empty() {
        let ids = purchases.items.iter().map(|row| Ref::new(row.id));
        let query = Query::new(Line::PURCHASE.is_in(ids));
        for line in cmd.all(&query).await? {
            grouped.entry(line.purchase.id()).or_default().push(line);
        }
    }
    let mut items = Vec::with_capacity(purchases.items.len());
    for purchase in purchases.items {
        let lines = grouped.remove(&purchase.id).ok_or(Error::Storage)?;
        items.push(receipt(purchase, lines)?);
    }
    cmd.commit().await?;
    Ok(List {
        items,
        page,
        has_next: purchases.has_next,
    })
}

pub async fn image(
    mut cmd: Command,
    org: Key<Organization>,
    id: Key<Purchase>,
    thumbnail: bool,
) -> Result<(Vec<u8>, &'static str)> {
    let member = membership(&mut cmd, org).await?;
    let order = cmd.get(&owned_by(member.user), id).await?;
    if !order.has_image {
        return Err(Error::NotFound);
    }
    cmd.image(order.id, thumbnail).await
}
