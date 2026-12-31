//! Sell one unit per linked product, add the product lookup index on live
//! links, then open the same orders with the current quantity-aware Shop.
use nuages::{
    data::{FillKind, MigrationDecision},
    prelude::*,
};
use serde_json::json;
use shop_app::models::{Category, Line, Membership, Organization, Product, Purchase, Tag};

// The installed catalog used an explicit link model. Keep its definition
// independent of the current model so the upgrade exercises adoption.
#[derive(Model)]
#[model(name = "shop.Product", table = "shop_product", scope = organization,
        unique(organization, code), index(organization, category))]
struct OriginalProduct {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    organization: Ref<Organization>,
    #[column(max_len = 128)]
    code: String,
    name: String,
    #[column(on_delete = Restrict)]
    category: Option<Ref<Category>>,
    #[column(max_len = 3)]
    currency: String,
    #[column(min = 0)]
    price_minor: i64,
    #[column(min = 0)]
    stock: i64,
}

#[derive(Model)]
#[model(name = "shop.ProductTag", table = "shop_product_tag", scope = organization,
        unique(organization, product, tag), index(organization, tag))]
struct OriginalLink {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    product: Ref<OriginalProduct>,
    #[column(on_delete = Restrict)]
    tag: Ref<Tag>,
}

#[derive(Model)]
#[model(name = "shop.Purchase", table = "shop_purchase", scope = organization,
        unique(organization, buyer, key_hash), index(organization, buyer, id))]
struct OriginalPurchase {
    id: Key<Self>,
    #[column(on_delete = Restrict)]
    organization: Ref<Organization>,
    #[column(on_delete = Restrict)]
    buyer: Ref<User>,
    #[column(max_len = 64)]
    key_hash: String,
    #[column(max_len = 64)]
    request_hash: String,
    #[column(max_len = 3)]
    currency: String,
    #[column(min = 0)]
    total_minor: i64,
    has_image: bool,
    #[column(on_delete = Restrict)]
    approved_by: Option<Ref<User>>,
}

macro_rules! line {
    ($name:ident $(, $index:meta)? $(; $amount:ident)?) => {
        #[derive(Model)]
        #[model(name = "shop.Line", table = "shop_line", scope = organization,
            unique(organization, purchase, product) $(, $index)?)]
        struct $name {
            id: Key<Self>,
            #[column(on_delete = Restrict)]
            organization: Ref<Organization>,
            #[column(on_delete = Restrict)]
            purchase: Ref<OriginalPurchase>,
            #[column(on_delete = Restrict)]
            product: Ref<OriginalProduct>,
            #[column(max_len = 128)]
            code: String,
            name: String,
            #[column(max_len = 3)]
            currency: String,
            #[column(min = 0)]
            unit_price_minor: i64,
            $(
                #[column(min = 1)]
                $amount: i64,
            )?
        }
    }
}

line!(OneUnit);
line!(Indexed, index(organization, product));
line!(Quantified, index(organization, product); quantity);

pub(super) struct Previous {
    org: Key<Organization>,
    product: Key<Product>,
    tag: Key<Tag>,
    tag_link: i64,
    order: i64,
    line: i64,
}

pub(super) async fn previous(
    root: &std::path::Path,
    database: Option<&str>,
    password: &str,
) -> Result<Previous> {
    let earlier = || {
        let mut app = App::new("Shop")
            .accounts(Accounts::username().signup().password_confirmation())
            .model::<Organization>()
            .model::<Membership>()
            .model::<Category>()
            .model::<OriginalProduct>()
            .model::<Tag>()
            .model::<OriginalLink>()
            .model::<OriginalPurchase>();
        if let Some(url) = database {
            app = app.database_url(url);
        }
        app
    };
    let project = earlier().project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let buyer = app
        .auth()?
        .create_user("previous", password)
        .await?
        .key_for::<User>()
        .unwrap();
    let reviewer = app
        .auth()?
        .create_user("previous-reviewer", password)
        .await?
        .key_for::<User>()
        .unwrap();
    let mut tx = app.transaction().await?;
    let org = tx
        .insert(vec![
            Organization::SLUG.set("previous".parse()?),
            Organization::NAME.set("Previous".into()),
        ])
        .await?
        .id;
    tx.scope(org)?;
    tx.insert::<Membership>(vec![Membership::USER.set(Ref::new(buyer))])
        .await?;
    tx.insert(vec![
        Membership::USER.set(Ref::new(reviewer)),
        Membership::APPROVAL_ROLE.set(Some("approver".into())),
    ])
    .await?;
    let product = tx
        .insert(vec![
            OriginalProduct::CODE.set("PEN".into()),
            OriginalProduct::NAME.set("PEN".into()),
            OriginalProduct::CATEGORY.set(None),
            OriginalProduct::STOCK.set(2),
            OriginalProduct::PRICE_MINOR.set(600),
            OriginalProduct::CURRENCY.set("KRW".into()),
        ])
        .await?
        .id;
    let tag = tx.insert(vec![Tag::NAME.set("Imported".into())]).await?.id;
    let tag_link = tx
        .insert(vec![
            OriginalLink::PRODUCT.set(Ref::new(product)),
            OriginalLink::TAG.set(Ref::new(tag)),
        ])
        .await?
        .id
        .get();
    let order = tx
        .insert(vec![
            OriginalPurchase::BUYER.set(Ref::new(buyer)),
            OriginalPurchase::KEY_HASH.set("a".repeat(64)),
            OriginalPurchase::REQUEST_HASH.set("b".repeat(64)),
            OriginalPurchase::CURRENCY.set("KRW".into()),
            OriginalPurchase::TOTAL_MINOR.set(450),
            OriginalPurchase::HAS_IMAGE.set(false),
            OriginalPurchase::APPROVED_BY.set(Some(Ref::new(reviewer))),
        ])
        .await?
        .id;
    tx.commit().await?;
    app.close().await;

    // Both endpoints predate the through table. Its surrogate key, organization
    // and historical price must survive each later schema change.
    let linked = earlier().model::<OneUnit>().project(root)?;
    let changes = linked.migrations().preview()?.unwrap().changes;
    let draft = linked.migrations().review_draft()?;
    assert!(draft.blocker.is_none() && draft.decisions.is_empty());
    assert_eq!(draft.automatic, changes);
    assert!(
        matches!(changes.as_slice(), [MigrationChange::CreateTable { model, .. }] if model == "shop.Line")
    );
    linked.migrations().make()?;
    linked.migration_command("apply").await?;
    let app = linked.start().await?;
    let mut tx = app.transaction().await?;
    tx.scope(org)?;
    let line = tx
        .insert(vec![
            OneUnit::PURCHASE.set(Ref::new(order)),
            OneUnit::PRODUCT.set(Ref::new(product)),
            OneUnit::CODE.set("PEN".into()),
            OneUnit::NAME.set("Blue pen".into()),
            OneUnit::CURRENCY.set("KRW".into()),
            OneUnit::UNIT_PRICE_MINOR.set(450),
        ])
        .await?
        .id;
    tx.commit().await?;
    app.close().await;

    let indexed = earlier().model::<Indexed>().project(root)?;
    let changes = indexed.migrations().preview()?.unwrap().changes;
    let draft = indexed.migrations().review_draft()?;
    assert!(draft.blocker.is_none() && draft.decisions.is_empty());
    assert_eq!(draft.automatic, changes);
    assert!(matches!(changes.as_slice(),
        [MigrationChange::AlterKey { model, columns, unique: false, add: true }]
        if model == "shop.Line" && columns == &["organization_id", "product_id"]));
    indexed.migrations().make()?;
    indexed.migration_command("apply").await?;

    // Only the old app guarantees one unit per link. Preserve the earlier
    // manual decision before adding a generated subtotal in the current app.
    let quantified = earlier().model::<Quantified>().project(root)?;
    let draft = quantified.migrations().review_draft()?;
    assert!(draft.blocker.is_some());
    assert!(matches!(draft.decisions.as_slice(),
        [MigrationDecision::Fill { model, field, kind: FillKind::Integer, minimum: Some(1), has_default: false, .. }]
        if model == "shop.Line" && field == "quantity"));
    assert!(quantified.migrations().preview().is_err());
    quantified
        .migrations()
        .make_with(&[Upgrade::fill_integer::<Quantified>("quantity", 1)])?;
    quantified.migration_command("apply").await?;
    Ok(Previous {
        org,
        product: Key::new(product.get())?,
        tag,
        tag_link,
        order: order.get(),
        line: line.get(),
    })
}

pub(super) async fn check(app: &Application, previous: Previous, password: &str) -> Result<()> {
    let Previous {
        org,
        product,
        tag,
        tag_link,
        order,
        line,
    } = previous;
    let mut tx = app.snapshot().await?;
    tx.scope(org)?;
    let imported = tx.one(&Product::TAGS.links_for(product)?).await?;
    assert_eq!(imported.id.get(), tag_link);
    assert_eq!(imported.organization.id(), org);
    assert_eq!(imported.tag.id(), tag);
    assert_eq!(
        tx.one(&Product::TAGS.reverse().links_for(tag)?).await?.id,
        imported.id
    );
    let row = tx.one(&QuerySet::<Purchase>::new(Filter::all())).await?;
    assert_eq!(row.id.get(), order);
    assert_eq!(row.total_minor, 450);
    assert_eq!(row.currency, "KRW");
    assert_eq!(row.buyer_acknowledged, None);
    assert!(row.approved_by.is_some());
    assert_eq!(row.approved_at, None);
    let link = tx.one(&Line::query()).await?;
    assert_eq!(link.id.get(), line);
    assert_eq!(link.purchase.id(), row.id);
    assert_eq!(link.product.id(), product);
    assert_eq!(link.organization.id(), org);
    assert_eq!(link.quantity, 1);
    assert_eq!(link.subtotal_minor, row.total_minor);
    tx.commit().await?;

    let mut tx = app.transaction().await?;
    tx.scope(org)?;
    let recalculated = tx
        .update(&Line::query(), link.id, None, vec![Line::QUANTITY.set(3)])
        .await?;
    assert_eq!(recalculated.subtotal_minor, 1350);
    assert!(matches!(
        tx.update(
            &Line::query(),
            link.id,
            None,
            vec![Line::SUBTOTAL_MINOR.set(1)]
        )
        .await,
        Err(Error::Invalid("subtotal_minor"))
    ));
    // Preserve the buyer's order as it was before exercising the update.
    tx.rollback().await?;

    let mut tx = app.transaction().await?;
    tx.scope(org)?;
    let duplicate = tx
        .insert(vec![
            Line::PURCHASE.set(link.purchase),
            Line::PRODUCT.set(link.product),
            Line::CODE.set(link.code),
            Line::NAME.set(link.name),
            Line::CURRENCY.set(link.currency),
            Line::UNIT_PRICE_MINOR.set(link.unit_price_minor),
            Line::QUANTITY.set(2),
        ])
        .await;
    assert!(matches!(duplicate, Err(Error::Duplicate)));
    tx.rollback().await?;

    let mut buyer = super::login(app, "previous", password).await?;
    let receipt = buyer
        .get(&format!("/api/organizations/{org}/orders/{order}/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        receipt["lines"],
        json!([{
            "product_id":product, "code":"PEN", "name":"Blue pen",
            "unit_price_minor":"450", "quantity":"1", "subtotal_minor":"450"
        }])
    );
    let report = buyer
        .get(&format!("/api/organizations/{org}/spending/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(report["items"][0]["units"], "1");
    assert_eq!(
        report["items"][0]["products"],
        json!([{"id":product,"name":"PEN"}])
    );
    let mut reviewer = super::login(app, "previous-reviewer", password).await?;
    let sales = reviewer
        .get(&format!(
            "/api/organizations/{org}/approvals/monthly-sales/?month=2024-03&time_zone=UTC"
        ))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(sales["undated_orders"], "1");
    assert_eq!(sales["items"], json!([]));
    Ok(())
}
