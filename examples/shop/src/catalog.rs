//! Application-owned authorization and batched product projections.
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
    let products = Product::query().order_by(Product::ID.asc());
    let rows = project(&mut cmd, &products, page, PAGE_SIZE).await?;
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
    let products = Product::query().filter(Product::ID.eq(id));
    let view = project(&mut cmd, &products, 1, 1)
        .await?
        .items
        .pop()
        .ok_or(Error::NotFound)?;
    cmd.commit().await?;
    Ok(view)
}

/// One optional category per product, then one batch of ordered tags for
/// the visible product keys. Both reads use the authenticated snapshot.
async fn project(
    cmd: &mut Command,
    products: &Query<Product>,
    number: u32,
    size: u32,
) -> Result<Page<ProductView>> {
    let categories = Category::query();
    let tags = Tag::query().order_by(Tag::ID.asc());
    let links = ProductTag::query();
    let fields = (
        Product::ID,
        Product::CODE,
        Product::NAME,
        Product::CURRENCY,
        Product::PRICE_MINOR,
        Product::STOCK,
    );
    let page = products
        .project(fields)
        .select_related(
            Product::CATEGORY,
            categories.project((Category::ID, Category::NAME)),
        )?
        .load_page(cmd, number, size)
        .await?
        .prefetch_through(
            &links,
            ProductTag::PRODUCT,
            ProductTag::TAG,
            tags.project((Tag::ID, Tag::NAME)),
        )
        .await?
        .into_page();
    Ok(page.map(
        |(((id, code, name, currency, price, stock), category), tags)| ProductView {
            id,
            code,
            name,
            currency,
            price_minor: price.to_string(),
            stock: stock.to_string(),
            category: category.map(|(id, name)| NamedRef {
                id: id.to_string(),
                name,
            }),
            tags: tags
                .into_iter()
                .map(|(id, name)| NamedRef {
                    id: id.to_string(),
                    name,
                })
                .collect(),
        },
    ))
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
