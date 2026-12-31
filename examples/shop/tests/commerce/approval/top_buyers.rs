//! A second tenant with eleven buyers in each currency. This fixture only
//! needs purchase facts. The caller also verifies a real approved checkout.
use super::{Client, Fixture};
use nuages::prelude::*;
use serde_json::json;
use shop_app::models::{Membership, Organization, Purchase};

pub(super) fn order(
    user: Key<User>,
    currency: &str,
    amount: i64,
    nonce: usize,
    approver: Option<Key<User>>,
) -> Vec<Assignment<Purchase>> {
    vec![
        Purchase::BUYER.set(Ref::new(user)),
        Purchase::KEY_HASH.set(format!("{nonce:064x}")),
        Purchase::REQUEST_HASH.set("0".repeat(64)),
        Purchase::CURRENCY.set(currency.to_owned()),
        Purchase::TOTAL_MINOR.set(amount),
        Purchase::HAS_IMAGE.set(false),
        Purchase::APPROVED_BY.set(approver.map(Ref::new)),
    ]
}

pub(super) async fn exercise(
    app: &Application,
    fixture: &Fixture,
    browser: &mut Client,
    manager: Key<User>,
    password: &str,
) -> Result<()> {
    let mut buyers = vec![
        fixture.buyer,
        fixture.peer,
        app.auth()?
            .find_user("previous")
            .await?
            .key_for::<User>()
            .unwrap(),
    ];
    for i in buyers.len()..11 {
        buyers.push(
            app.auth()?
                .create_user(&format!("ranked{i}"), password)
                .await?
                .key_for::<User>()
                .unwrap(),
        );
    }
    buyers.sort_unstable_by_key(|id| id.get());
    let mut tx = app.transaction().await?;
    let org = tx
        .insert(vec![
            Organization::SLUG.set("regional".parse()?),
            Organization::NAME.set("Regional".into()),
        ])
        .await?
        .id;
    tx.scope(org)?;
    tx.insert(vec![
        Membership::USER.set(Ref::new(manager)),
        Membership::APPROVAL_ROLE.set(Some("approver".into())),
    ])
    .await?;
    tx.insert_many(
        buyers
            .iter()
            .map(|id| vec![Membership::USER.set(Ref::new(*id))])
            .collect(),
    )
    .await?;
    let mut purchases = Vec::new();
    let krw = [51, 100, 90, 80, 70, 60, 50, 40, 30, 9, 9];
    for (i, &buyer) in buyers.iter().enumerate() {
        purchases.push(order(buyer, "KRW", krw[i], 1, Some(manager)));
        purchases.push(order(buyer, "USD", i as i64 + 1, 2, Some(manager)));
    }
    // Two equal amounts count separately. A pending order must neither
    // change the winner nor introduce a currency without any approvals.
    purchases.push(order(buyers[0], "KRW", 51, 3, Some(manager)));
    purchases.push(order(buyers[10], "KRW", 1_000_000, 4, None));
    purchases.push(order(buyers[0], "EUR", 80, 5, None));
    tx.insert_many(purchases).await?;
    tx.commit().await?;

    let path = format!("/api/organizations/{org}/approvals/top-buyers/");
    let mut expected = Vec::new();
    for i in 0..10 {
        let total = if i == 0 { 102 } else { krw[i] };
        expected.push(json!({
            "currency":"KRW", "buyer_id":buyers[i],
            "orders": if i == 0 { "2" } else { "1" },
            "total_minor":total.to_string(),
        }));
    }
    for i in (1..11).rev() {
        expected.push(json!({
            "currency":"USD", "buyer_id":buyers[i], "orders":"1",
            "total_minor":(i + 1).to_string()
        }));
    }
    assert_eq!(
        browser.get(&path).await?.expect_status(200).json()?,
        json!({"items":expected})
    );

    // Downgrading a still-active reviewer takes effect on the same session.
    let mut tx = app.transaction().await?;
    tx.scope(org)?;
    let reviewer = Membership::query().filter_expr(Membership::USER.belongs_to(manager));
    let row = tx.one(&reviewer).await?;
    tx.update(
        &reviewer,
        row.id,
        None,
        vec![Membership::APPROVAL_ROLE.set(Some("viewer".into()))],
    )
    .await?;
    tx.commit().await?;
    browser.get(&path).await?.expect_status(404);
    Ok(())
}
