//! Install just the pre-report purchase and its dependencies. The normal
//! Shop migration then adds the marker to a table with existing records.
use nuages::prelude::*;
use shop_app::models::{Organization, Purchase};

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

pub(super) async fn previous(
    root: &std::path::Path,
    database: Option<&str>,
    password: &str,
) -> Result<Key<Organization>> {
    let mut definition = App::new("Shop")
        .accounts(Accounts::username().signup().password_confirmation())
        .model::<Organization>()
        .model::<OriginalPurchase>();
    if let Some(url) = database {
        definition = definition.database_url(url);
    }
    let project = definition.project(root)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let buyer = app
        .auth()?
        .create_user("previous", password)
        .await?
        .key_for::<User>()
        .unwrap();
    let mut tx = app.transaction().await?;
    let org = tx
        .insert(vec![
            Organization::SLUG.set("previous".into()),
            Organization::NAME.set("Previous".into()),
        ])
        .await?;
    tx.scope(org.id)?;
    tx.insert(vec![
        OriginalPurchase::BUYER.set(Ref::new(buyer)),
        OriginalPurchase::KEY_HASH.set("a".repeat(64)),
        OriginalPurchase::REQUEST_HASH.set("b".repeat(64)),
        OriginalPurchase::CURRENCY.set("KRW".into()),
        OriginalPurchase::TOTAL_MINOR.set(450),
        OriginalPurchase::HAS_IMAGE.set(false),
    ])
    .await?;
    tx.commit().await?;
    app.close().await;
    Ok(org.id)
}

pub(super) async fn check(app: &Application, org: Key<Organization>) -> Result<()> {
    let mut tx = app.snapshot().await?;
    tx.scope(org)?;
    let row = tx.one(&Query::<Purchase>::new(Filter::all())).await?;
    assert_eq!(row.total_minor, 450);
    assert_eq!(row.currency, "KRW");
    assert_eq!(row.buyer_acknowledged, None);
    tx.commit().await
}
