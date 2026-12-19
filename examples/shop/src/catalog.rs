//! Application-owned authorization and batched product projections.
use std::collections::{HashMap, HashSet};

use nuages::prelude::*;
use serde::Serialize;

use crate::models::{Category, Membership, Organization, Product, ProductTag, Tag};

pub(crate) const PAGE_SIZE: u32 = 20;

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct List<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub has_next: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct NamedRef {
    #[schemars(regex(pattern = "^[1-9][0-9]*$"))]
    pub id: String,
    pub name: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ProductView {
    #[schemars(with = "String", regex(pattern = "^[1-9][0-9]*$"))]
    pub id: Key<Product>,
    pub code: String,
    pub name: String,
    pub currency: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub price_minor: String,
    #[schemars(regex(pattern = "^(0|[1-9][0-9]*)$"))]
    pub stock: String,
    pub category: Option<NamedRef>,
    pub tags: Vec<NamedRef>,
}

/// Select the mandatory scope before querying its membership table. The
/// authenticated principal is the only source of the membership's user ID.
pub(crate) async fn membership(cmd: &mut Command, org: Key<Organization>) -> Result<Membership> {
    let user = cmd.actor().key_for::<User>().ok_or(Error::Forbidden)?;
    cmd.scope(org)?;
    let query = Query::new(Membership::USER.belongs_to(user));
    let member = if cmd.is_read_only() {
        cmd.one(&query).await?
    } else {
        cmd.lock_one(&query).await?
    };
    if !member.active {
        return Err(Error::NotFound);
    }
    Ok(member)
}

pub async fn list(
    mut cmd: Command,
    org: Key<Organization>,
    page: u32,
) -> Result<List<ProductView>> {
    membership(&mut cmd, org).await?;
    let query = Query::new(Filter::all()).order_by(Product::ID.asc());
    let rows = cmd.page(&query, page, PAGE_SIZE).await?;
    let items = project(&mut cmd, rows.items).await?;
    cmd.commit().await?;
    Ok(List {
        items,
        page,
        has_next: rows.has_next,
    })
}

pub async fn get(
    mut cmd: Command,
    org: Key<Organization>,
    id: Key<Product>,
) -> Result<ProductView> {
    membership(&mut cmd, org).await?;
    let row = cmd.get(&Query::new(Filter::all()), id).await?;
    let view = project(&mut cmd, vec![row])
        .await?
        .pop()
        .ok_or(Error::Storage)?;
    cmd.commit().await?;
    Ok(view)
}

/// Page products first. Neither shared tags nor optional categories should
/// duplicate products, shorten a page or multiply inventory values.
async fn project(cmd: &mut Command, products: Vec<Product>) -> Result<Vec<ProductView>> {
    if products.is_empty() {
        return Ok(Vec::new());
    }
    let category_ids = products
        .iter()
        .filter_map(|p| p.category.map(Ref::id))
        .collect::<HashSet<_>>();
    let mut categories = HashMap::new();
    if !category_ids.is_empty() {
        for row in cmd
            .all(&Query::new(Category::ID.is_in(category_ids)))
            .await?
        {
            categories.insert(
                row.id,
                NamedRef {
                    id: row.id.to_string(),
                    name: row.name,
                },
            );
        }
    }
    let ids = products.iter().map(|p| Ref::new(p.id));
    let links = cmd
        .all(&Query::new(ProductTag::PRODUCT.is_in(ids)).order_by(ProductTag::TAG.asc()))
        .await?;
    let tag_ids: Vec<_> = links
        .iter()
        .map(|link| link.tag.id())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut names = HashMap::new();
    // Bound placeholders even for a single product with many tags. This
    // controls query size without imposing a business limit on tag count.
    for chunk in tag_ids.chunks(512) {
        let query = Query::new(Tag::ID.is_in(chunk.iter().copied()));
        for row in cmd.all(&query).await? {
            names.insert(
                row.id,
                NamedRef {
                    id: row.id.to_string(),
                    name: row.name,
                },
            );
        }
    }
    let mut by_product = HashMap::<Key<Product>, Vec<NamedRef>>::new();
    for link in links {
        let tag = names.get(&link.tag.id()).ok_or(Error::Storage)?;
        by_product
            .entry(link.product.id())
            .or_default()
            .push(tag.clone());
    }
    products
        .into_iter()
        .map(|product| {
            let category = product
                .category
                .map(|c| categories.get(&c.id()).cloned().ok_or(Error::Storage))
                .transpose()?;
            Ok(ProductView {
                id: product.id,
                code: product.code,
                name: product.name,
                currency: product.currency,
                price_minor: product.price_minor.to_string(),
                stock: product.stock.to_string(),
                category,
                tags: by_product.remove(&product.id).unwrap_or_default(),
            })
        })
        .collect()
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Seed {
    #[schemars(with = "String")]
    pub organization_id: Key<Organization>,
    #[schemars(with = "Vec<String>")]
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
    let orgs = Query::new(Organization::SLUG.eq("demo".into()));
    let org = match cmd.first(&orgs).await? {
        Some(row) => cmd.lock(&orgs, row.id).await?,
        None => {
            cmd.insert::<Organization>(vec![
                Organization::SLUG.set("demo".into()),
                Organization::NAME.set("Demo Stationery".into()),
            ])
            .await?
        }
    };
    cmd.scope(org.id)?;
    if !cmd
        .exists(&Query::new(Membership::USER.belongs_to(user)))
        .await?
    {
        cmd.insert::<Membership>(vec![
            Membership::USER.set(Ref::new(user)),
            Membership::CAN_ORDER.set(true),
        ])
        .await?;
    }
    let category = match cmd
        .first(&Query::new(Category::NAME.eq("Notebooks".into())))
        .await?
    {
        Some(row) => row,
        None => {
            cmd.insert::<Category>(vec![Category::NAME.set("Notebooks".into())])
                .await?
        }
    };
    let mut tags = Vec::new();
    for name in ["Stationery", "Paper"] {
        let tag = match cmd.first(&Query::new(Tag::NAME.eq(name.into()))).await? {
            Some(row) => row,
            None => cmd.insert::<Tag>(vec![Tag::NAME.set(name.into())]).await?,
        };
        tags.push(Ref::new(tag.id));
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
        let product = match cmd
            .first(&Query::new(Product::CODE.eq(code.into())))
            .await?
        {
            Some(row) => row,
            None => {
                let product = cmd
                    .insert::<Product>(vec![
                        Product::CODE.set(code.into()),
                        Product::NAME.set(name.into()),
                        Product::PRICE_MINOR.set(price),
                        Product::CURRENCY.set("KRW".into()),
                        Product::STOCK.set(stock),
                        Product::CATEGORY.set(category),
                    ])
                    .await?;
                for &tag in tags.iter().take(tag_count) {
                    cmd.insert::<ProductTag>(vec![
                        ProductTag::PRODUCT.set(Ref::new(product.id)),
                        ProductTag::TAG.set(tag),
                    ])
                    .await?;
                }
                product
            }
        };
        product_ids.push(product.id);
    }
    cmd.commit().await?;
    Ok(Seed {
        organization_id: org.id,
        product_ids,
    })
}
