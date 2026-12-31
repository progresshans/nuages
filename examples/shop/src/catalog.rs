//! Application-owned authorization and batched product projections.
use nuages::{dto, prelude::*};
use serde::Serialize;

use crate::models::{Category, Membership, Organization, Product, Tag};

pub(crate) const PAGE_SIZE: u32 = 20;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema, FromQuery)]
#[from_query(Category, Tag, Product)]
pub struct NamedRef {
    #[schemars(with = "dto::PositiveInteger")]
    #[from_query(display)]
    pub id: String,
    pub name: String,
}

projection! {
    #[derive(Debug)]
    #[projection(dto)]
    pub ProductView for Product {
        id, code, name, currency,
        #[projection(wire = dto::NonNegativeInteger)]
        #[from_query(display)] price_minor,
        #[projection(wire = dto::NonNegativeInteger)]
        #[from_query(display)] stock,
        #[from_query(one = Category)] category: Option<NamedRef>,
        #[from_query(many = Tag, through = Product::TAGS)] tags: Vec<NamedRef>,
    }
}

#[queryset(Product)]
impl CatalogQueries {
    /// Use stable catalog order and include the buyer-facing category and tags.
    pub(crate) fn catalog(self) -> Selected<Product, ProductView> {
        self.order_by(|p| p.id.asc()).select::<ProductView>()
    }
}

/// Organization membership comes from the command's authenticated actor.
/// The order workflow checks its own can_order permission on this row.
pub(crate) async fn membership(cmd: &mut Command, org: Key<Organization>) -> Result<Membership> {
    cmd.membership(org, Membership::USER, Membership::ACTIVE)
        .await
}

pub async fn list(
    mut cmd: Command,
    org: Key<Organization>,
    page: u32,
) -> Result<Page<ProductView>> {
    membership(&mut cmd, org).await?;
    cmd.run(Product::catalog().page((page, PAGE_SIZE))).await
}

pub async fn get(
    mut cmd: Command,
    org: Key<Organization>,
    id: Key<Product>,
) -> Result<ProductView> {
    membership(&mut cmd, org).await?;
    cmd.run(ProductView::get(id)).await
}

/// Resolve the lines of a saved cart before checkout. A missing or
/// out-of-organization item stays in its original position. Order placement
/// still rechecks the prices and quantities under lock.
pub async fn cart(
    mut cmd: Command,
    org: Key<Organization>,
    lines: &[Key<Product>],
) -> Result<Vec<Option<ProductView>>> {
    membership(&mut cmd, org).await?;
    cmd.run(ProductView::get(lines)).await
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Seed {
    pub organization_id: Key<Organization>,
    pub product_ids: Vec<Key<Product>>,
}

/// Apply an exact, positive factor to the visible catalog prices. Keep the
/// original currency, order, duplicate lines and missing slots. A price
/// preview does not reserve stock or affect any historical receipt.
#[derive(Serialize)]
pub struct PricePreview {
    pub currency: String,
    pub adjusted_minor: WideDecimal<38, 12>,
}

pub async fn preview_prices(
    mut cmd: Command,
    org: Key<Organization>,
    lines: &[Key<Product>],
    factor: WideDecimal<38, 12>,
) -> Result<Vec<Option<PricePreview>>> {
    if factor.scaled() <= 0 {
        return Err(Error::field("factor", "too_small"));
    }
    membership(&mut cmd, org).await?;
    let prices = cmd
        .run(Product::values(|p| (p.currency, p.price_minor)).get(lines))
        .await?;
    prices
        .into_iter()
        .map(|price| {
            price
                .map(|(currency, minor)| {
                    Ok(PricePreview {
                        currency,
                        adjusted_minor: factor.checked_mul_int(minor)?,
                    })
                })
                .transpose()
        })
        .collect()
}

/// Trusted CLI setup only. Repeating it can add another registered buyer
/// but never restocks sold products or reverses an existing membership change.
pub async fn seed(app: &Application, username: &str) -> Result<Seed> {
    let user = app
        .auth()?
        .find_user(username)
        .await?
        .key_for::<User>()
        .ok_or(Error::Forbidden)?;
    let mut cmd = app.command(user).await?;
    let (org, _) = cmd
        .get_or_create(
            [Organization::SLUG.set("demo".parse()?)],
            [Organization::NAME.set("Demo Stationery".into())],
        )
        .await?;
    cmd.scope(org.id)?;
    cmd.get_or_create(
        [Membership::USER.set(Ref::new(user))],
        [Membership::CAN_ORDER.set(true)],
    )
    .await?;
    let (category, _) = cmd
        .get_or_create([Category::NAME.set("Notebooks".into())], [])
        .await?;
    let mut tags = Vec::new();
    for name in ["Stationery", "Paper"] {
        let (tag, _) = cmd.get_or_create([Tag::NAME.set(name.into())], []).await?;
        tags.push(tag.id);
    }
    let mut product_ids = Vec::new();
    for (code, name, price, stock, category, tag_count) in [
        (
            "NOTE-A5",
            "A5 Notebook",
            4800,
            8,
            Some(Ref::new(category.id)),
            2,
        ),
        ("PEN-05", "Gel Pen", 1200, 12, None, 1),
    ] {
        let (product, created) = cmd
            .get_or_create(
                [Product::CODE.set(code.into())],
                [
                    Product::NAME.set(name.into()),
                    Product::PRICE_MINOR.set(price),
                    Product::CURRENCY.set("KRW".into()),
                    Product::STOCK.set(stock),
                    Product::CATEGORY.set(category),
                ],
            )
            .await?;
        if created {
            Product::TAGS
                .edit(&mut cmd, product.id)?
                .add(&tags[..tag_count])
                .await?;
        }
        product_ids.push(product.id);
    }
    cmd.commit().await?;
    Ok(Seed {
        organization_id: org.id,
        product_ids,
    })
}

/// Search inside one tag label. The catalog still shows the product's
/// other tags, and the buyer must belong to the selected organization.
pub async fn search_tag(
    mut cmd: Command,
    org: Key<Organization>,
    phrase: &str,
    uncategorized_only: bool,
    page: u32,
) -> Result<Page<ProductView>> {
    membership(&mut cmd, org).await?;
    let mut matches = ProductView::query().filter(|p| {
        phrase
            .split_whitespace()
            .fold(Filter::all(), |terms, word| {
                terms & p.tags.name.icontains(word)
            })
    });
    if uncategorized_only {
        matches = matches.filter(|p| p.category.name.is_null());
    }
    cmd.run(matches.order_by(|p| p.id.asc()).page((page, PAGE_SIZE)))
        .await
}

/// The counter uses this organization's links and tags. Keeping the product
/// allows callers to build a report without querying its model again.
#[derive(Annotations)]
pub struct TaggedProduct {
    #[source]
    pub product: Product,
    #[count(tags)]
    pub tag_count: i64,
}

pub async fn tagged_products(
    mut cmd: Command,
    org: Key<Organization>,
    minimum: i64,
    page: u32,
) -> Result<Page<TaggedProduct>> {
    membership(&mut cmd, org).await?;
    let ranked = Product::annotate_as::<TaggedProduct>()
        .filter(|p| p.tag_count.gte(minimum))
        .order_by(|p| (p.tag_count, p.code.asc()));
    cmd.run(ranked.page((page, PAGE_SIZE))).await
}

/// Compare a saved cart with a tag-count filter without dropping a line
/// or making one query per product. A gap never discloses another shop.
pub async fn tagged_cart(
    mut cmd: Command,
    org: Key<Organization>,
    minimum: i64,
    lines: &[Key<Product>],
) -> Result<Vec<Option<TaggedProduct>>> {
    membership(&mut cmd, org).await?;
    let products = Product::annotate_as::<TaggedProduct>().filter(|p| p.tag_count.gte(minimum));
    cmd.run(products.get(lines)).await
}
