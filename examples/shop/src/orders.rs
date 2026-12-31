//! A single authorized command owns stock, purchase, lines, the optional
//! attachment, audit and notification. An idempotent replay only reads them.
use std::{borrow::Borrow, collections::BTreeMap, sync::Arc};

use nuages::{data::LoadedRow, dto, prelude::*};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    catalog::{PAGE_SIZE, membership},
    models::{Line, Membership, Organization, Product, Purchase},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceOrder {
    pub idempotency_key: String,
    pub lines: Vec<RequestedLine>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestedLine {
    pub product_id: Key<Product>,
    pub quantity: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Receipt {
    pub id: Key<Purchase>,
    pub organization_id: Key<Organization>,
    pub currency: String,
    #[schemars(with = "dto::NonNegativeInteger")]
    pub total_minor: String,
    pub has_image: bool,
    pub lines: Vec<ReceiptLine>,
}

#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct ReceiptLine {
    pub product_id: Key<Product>,
    pub code: String,
    pub name: String,
    #[schemars(with = "dto::NonNegativeInteger")]
    pub unit_price_minor: String,
    #[schemars(with = "dto::PositiveI64")]
    pub quantity: String,
    #[schemars(with = "dto::NonNegativeInteger")]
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
            // A trusted caller may submit PlaceOrder without a JSON route.
            // Reuse the model's integer grammar and minimum on both paths.
            let quantity = Line::QUANTITY
                .parse_integer(&line.quantity)
                .map_err(|_| invalid())?;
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

#[queryset(Purchase)]
impl PurchaseQueries {
    pub(crate) fn pending(self) -> Self {
        self.filter(|p| p.approved_by.is_null())
    }

    pub(crate) fn owned_by(self, buyer: Ref<User>) -> Self {
        self.filter(|p| p.buyer.eq(buyer))
    }

    pub(crate) fn unacknowledged(self) -> Self {
        // NULL on older purchases and explicit false both mean pending.
        self.exclude(|p| p.buyer_acknowledged.eq(Some(true)))
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Total {
    pub currency: String,
    pub orders: dto::PositiveCount,
    pub total_minor: dto::Count,
}

/// Aggregate the caller's authorized purchases directly. A purchase with
/// multiple products counts once, and equal amounts count separately.
pub(crate) async fn totals_by_currency(
    cmd: &mut Command,
    orders: QuerySet<Purchase>,
) -> Result<Vec<Total>> {
    let p = Purchase::cols();
    cmd.grouped(
        orders.group_by(|p| p.currency),
        (p.id.count(), p.total_minor.sum()),
    )
    .await?
    .into_iter()
    .map(|(currency, (count, amount))| {
        Ok(Total {
            currency,
            orders: dto::PositiveCount::new(count)?,
            total_minor: dto::Count::new(amount.ok_or(Error::Storage)?)?,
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
    let previous =
        Purchase::owned_by(member.user).filter(|p| p.key_hash.eq(intent.key_hash.clone()));
    if let Some(order) = cmd.first(&previous).await? {
        if order.request_hash != intent.request_hash {
            return Err(Error::Conflict("idempotency_conflict"));
        }
        let receipt = read_receipt(cmd, order).await?;
        return Ok((receipt, false));
    }

    // Normalization deduplicates and sorts the keys before taking any
    // product locks. Validate every locked snapshot before the stock write.
    let products = Product::query();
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
        receipt(purchase, [line])?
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

fn receipt(purchase: Purchase, lines: impl IntoIterator<Item = Line>) -> Result<Receipt> {
    receipt_from(purchase, lines, |line| (line.code, line.name))
}

/// Recompute the receipt from purchase-time snapshots before committing.
/// Checkout and detail can move their labels. Prefetched rows share them.
fn receipt_from<L: Borrow<Line>>(
    purchase: Purchase,
    lines: impl IntoIterator<Item = L>,
    labels: impl Fn(L) -> (String, String),
) -> Result<Receipt> {
    if !valid_currency(&purchase.currency) {
        return Err(Error::Storage);
    }
    let lines = lines.into_iter();
    let mut total = 0_i64;
    let mut items = Vec::with_capacity(lines.size_hint().0);
    for snapshot in lines {
        let line: &Line = snapshot.borrow();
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
        let product_id = line.product.id();
        let unit_price_minor = line.unit_price_minor.to_string();
        let quantity = line.quantity.to_string();
        let (code, name) = labels(snapshot);
        items.push(ReceiptLine {
            product_id,
            code,
            name,
            unit_price_minor,
            quantity,
            subtotal_minor: subtotal.to_string(),
        });
    }
    if items.is_empty() || total != purchase.total_minor {
        return Err(Error::Storage);
    }
    items.sort_unstable_by_key(|item| item.product_id.get());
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
    let query = Line::filter(|line| line.purchase.belongs_to(order.id));
    receipt(order, cmd.all(&query).await?)
}

pub async fn get(mut cmd: Command, org: Key<Organization>, id: Key<Purchase>) -> Result<Receipt> {
    let member = membership(&mut cmd, org).await?;
    let order = cmd.get(&Purchase::owned_by(member.user), id).await?;
    let receipt = read_receipt(&mut cmd, order).await?;
    cmd.commit().await?;
    Ok(receipt)
}

pub async fn list(mut cmd: Command, org: Key<Organization>, page: u32) -> Result<Page<Receipt>> {
    let member = membership(&mut cmd, org).await?;
    let orders = Purchase::owned_by(member.user)
        .order_by(|p| p.id)
        .prefetch(|p| p.lines);
    cmd.run(async move {
        let purchases = orders.page((page, PAGE_SIZE)).await?;
        purchases.try_map(|order| {
            let lines = Arc::clone(&order.lines);
            receipt_from(
                order.into_model(),
                lines.iter().map(LoadedRow::model),
                |line: &Line| (line.code.clone(), line.name.clone()),
            )
        })
    })
    .await
}

pub async fn image(
    mut cmd: Command,
    org: Key<Organization>,
    id: Key<Purchase>,
    thumbnail: bool,
) -> Result<(Vec<u8>, &'static str)> {
    let member = membership(&mut cmd, org).await?;
    let order = cmd.get(&Purchase::owned_by(member.user), id).await?;
    if !order.has_image {
        return Err(Error::NotFound);
    }
    cmd.image(order.id, thumbnail).await
}
