//! An organization owns every commerce record. The database enforces the
//! organization component of category, tag, purchase and product references.
use nuages::prelude::*;

#[derive(Model)]
#[model(name = "shop.Organization", table = "shop_organization",
        has_many(products = Product::ORGANIZATION))]
pub struct Organization {
    pub id: Key<Organization>,
    #[column(unique, max_len = 128)]
    pub slug: String,
    pub name: String,
}

#[derive(Model)]
#[model(name = "shop.Membership", table = "shop_membership",
        scope = organization, unique(organization, user))]
pub struct Membership {
    pub id: Key<Membership>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    pub user: Ref<User>,
    #[column(default = true)]
    pub active: bool,
    #[column(default = false)]
    pub can_order: bool,
    // Existing members keep only their previous catalog and order rights.
    #[column(max_len = 8)]
    pub approval_role: Option<String>,
}

#[derive(Model)]
#[model(name = "shop.Category", table = "shop_category",
        scope = organization, unique(organization, name))]
pub struct Category {
    pub id: Key<Category>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(max_len = 128)]
    pub name: String,
}

#[derive(Model)]
#[model(name = "shop.Tag", table = "shop_tag",
        scope = organization, unique(organization, name))]
pub struct Tag {
    pub id: Key<Tag>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(max_len = 128)]
    pub name: String,
}

#[derive(Model)]
#[model(name = "shop.Product", table = "shop_product", scope = organization,
        unique(organization, code), index(organization, category),
        many_to_many(tags = Tag, through = Product::TAGS))]
// Scalar metadata shared with the catalog response. Membership is
// checked by the service and this does not register an HTTP resource.
#[schema(fields(
    id,
    code(read_only),
    name(read_only),
    currency(read_only),
    price_minor(read_only),
    stock(read_only)
))]
pub struct Product {
    pub id: Key<Product>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(max_len = 128)]
    pub code: String,
    pub name: String,
    #[column(on_delete = Restrict)]
    pub category: Option<Ref<Category>>,
    #[column(max_len = 3)]
    pub currency: String,
    #[column(min = 0)]
    pub price_minor: i64,
    #[column(min = 0)]
    pub stock: i64,
}

#[derive(Model)]
#[model(name = "shop.ProductTag", table = "shop_product_tag", scope = organization,
        unique(organization, product, tag), index(organization, tag))]
pub struct ProductTag {
    pub id: Key<ProductTag>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    pub product: Ref<Product>,
    #[column(on_delete = Restrict)]
    pub tag: Ref<Tag>,
}

impl Product {
    pub const TAGS: nuages::data::ManyToMany<Product, ProductTag, Tag> =
        nuages::data::ManyToMany::new(ProductTag::PRODUCT, ProductTag::TAG);
}

#[derive(Model)]
#[model(name = "shop.Purchase", table = "shop_purchase", scope = organization,
        has_many(lines = Line::PURCHASE),
        unique(organization, buyer, key_hash), index(organization, buyer, id))]
pub struct Purchase {
    pub id: Key<Purchase>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    pub buyer: Ref<User>,
    #[column(max_len = 64)]
    pub key_hash: String,
    #[column(max_len = 64)]
    pub request_hash: String,
    #[column(max_len = 3)]
    pub currency: String,
    #[column(min = 0)]
    pub total_minor: i64,
    pub has_image: bool,
    #[column(on_delete = Restrict)]
    pub approved_by: Option<Ref<User>>,
    // Adding a nullable column preserves older purchases. Only Some(true)
    // means acknowledged, independently of approval.
    pub buyer_acknowledged: Option<bool>,
    // Old approvals have a reviewer but no reliable time of approval.
    pub approved_at: Option<UtcDateTime>,
}

#[derive(Model)]
#[model(name = "shop.Line", table = "shop_line", scope = organization,
        unique(organization, purchase, product), index(organization, product))]
pub struct Line {
    pub id: Key<Line>,
    #[column(on_delete = Restrict)]
    pub organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    pub purchase: Ref<Purchase>,
    #[column(on_delete = Restrict)]
    pub product: Ref<Product>,
    // A receipt remains meaningful after a catalog rename or price change.
    #[column(max_len = 128)]
    pub code: String,
    pub name: String,
    #[column(max_len = 3)]
    pub currency: String,
    #[column(min = 0)]
    pub unit_price_minor: i64,
    #[column(label = "수량", min = 1)]
    pub quantity: i64,
}

pub fn register(app: App) -> App {
    app.model::<Organization>()
        .model::<Membership>()
        .model::<Category>()
        .model::<Tag>()
        .model::<Product>()
        .model::<ProductTag>()
        .model::<Purchase>()
        .model::<Line>()
}
