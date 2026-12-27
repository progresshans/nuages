//! Application-owned authorization and batched product projections.
use nuages::{dto, prelude::*};
use serde::Serialize;

use crate::models::{Category, Membership, Organization, Product, ProductTag, Tag};

pub(crate) const PAGE_SIZE: u32 = 20;

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct List<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub has_next: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema, FromQuery)]
#[from_query(Category, Tag)]
pub struct NamedRef {
    #[schemars(with = "dto::PositiveInteger")]
    #[from_query(display)]
    pub id: String,
    pub name: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema, FromQuery)]
#[from_query(Product)]
pub struct ProductView {
    pub id: Key<Product>,
    pub code: String,
    pub name: String,
    pub currency: String,
    #[schemars(with = "dto::NonNegativeInteger")]
    #[from_query(display)]
    pub price_minor: String,
    #[schemars(with = "dto::NonNegativeInteger")]
    #[from_query(display)]
    pub stock: String,
    #[from_query(one = Category)]
    pub category: Option<NamedRef>,
    #[from_query(many = Tag, through(ProductTag, product, tag))]
    pub tags: Vec<NamedRef>,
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
) -> Result<List<ProductView>> {
    membership(&mut cmd, org).await?;
    let products = Product::query().asc(|p| p.id);
    let rows = products
        .page_as::<ProductView>(&mut cmd, page, PAGE_SIZE)
        .await?;
    cmd.commit().await?;
    Ok(List {
        items: rows.items,
        page: rows.page,
        has_next: rows.has_next,
    })
}

pub async fn get(
    mut cmd: Command,
    org: Key<Organization>,
    id: Key<Product>,
) -> Result<ProductView> {
    membership(&mut cmd, org).await?;
    let products = Product::filter(|p| p.id.eq(id));
    let view = products
        .page_as::<ProductView>(&mut cmd, 1, 1)
        .await?
        .items
        .pop()
        .ok_or(Error::NotFound)?;
    cmd.commit().await?;
    Ok(view)
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Seed {
    pub organization_id: Key<Organization>,
    pub product_ids: Vec<Key<Product>>,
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
            [Organization::SLUG.set("demo".into())],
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
            cmd.through(
                &Product::query(),
                product.id,
                ProductTag::PRODUCT,
                ProductTag::TAG,
                &Tag::query(),
            )?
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
