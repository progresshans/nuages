use nuages::prelude::*;
use serde_json::json;
use shop_app::models::*;

pub(crate) async fn submit_and_replay(app: &Application) -> Result<()> {
    let customer = app.test_user("page_customer").await?;
    let other = app.test_user("page_other").await?;
    let mut tx = app.transaction().await?;
    let org = tx
        .insert(vec![
            Organization::SLUG.set("page".parse()?),
            Organization::NAME.set("Page".into()),
        ])
        .await?
        .id;
    tx.scope(org)?;
    for actor in [customer.id(), other.id()] {
        tx.insert(vec![
            Membership::USER.set(Ref::new(Key::<User>::new(actor)?)),
            Membership::CAN_ORDER.set(true),
        ])
        .await?;
    }
    let item = tx.insert(super::product("PAPER", 12, 700, "KRW")).await?.id;
    tx.commit().await?;
    let key = item.to_string();
    let mut browser = customer.login().await?;
    let page = format!("/organizations/{org}/orders/new/");
    let api = format!("/api/organizations/{org}/orders/");
    let form = browser.get(&page).await?.expect_status(200);
    assert!(form.text()?.contains("name=\"lines.2.quantity\""));

    // Empty middle slots must not shift the user's field, even if the
    // combined quantity only fails after decoding and merging duplicate items.
    let fields = |n| {
        [
            ("idempotency_key", "paper-order"),
            ("lines.0.product_id", key.as_str()),
            ("lines.0.quantity", "2"),
            ("lines.1.product_id", ""),
            ("lines.1.quantity", ""),
            ("lines.2.product_id", key.as_str()),
            ("lines.2.quantity", n),
        ]
    };
    for n in ["", "9223372036854775807"] {
        let reply = browser
            .post_form(&page, &fields(n))
            .await?
            .expect_status(422);
        assert!(reply.text()?.contains("data-path=\"lines.2.quantity\""));
        assert!(reply.text()?.contains("value=\"paper-order\""));
    }
    let invalid = json!({"idempotency_key":"paper-order","lines":[
        {"product_id":item,"quantity":"2"},
        {"product_id":item,"quantity":"9223372036854775807"}]});
    let errors = browser
        .post_json(&api, invalid)
        .await?
        .expect_status(422)
        .json()?;
    assert_eq!(
        errors["errors"][0]["path"],
        json!(["lines", "1", "quantity"])
    );
    let mut tx = app.transaction().await?;
    tx.scope(org)?;
    assert_eq!(tx.count(&Purchase::query()).await?, 0);
    assert_eq!(tx.get(&Product::query(), item).await?.stock, 12);
    tx.rollback().await?;

    let posted = browser
        .post_form(&page, &fields("1"))
        .await?
        .expect_status(303);
    let detail = posted.header("location").ok_or(Error::Internal)?;
    let receipt = browser.get(detail).await?.expect_status(200);
    assert!(receipt.text()?.contains("PAPER"));
    assert!(receipt.text()?.contains("KRW 2100"));
    other.login().await?.get(detail).await?.expect_status(404);
    let payload =
        json!({"idempotency_key":"paper-order","lines":[{"product_id":item,"quantity":"3"}]});
    let result = browser
        .post_json(&api, payload)
        .await?
        .expect_status(200)
        .json()?;
    let id: Key<Purchase> = result["id"].as_str().unwrap().parse()?;
    assert_eq!(detail, format!("/organizations/{org}/orders/{id}/"));
    let mut tx = app.transaction().await?;
    tx.scope(org)?;
    assert_eq!(tx.count(&Purchase::query()).await?, 1);
    assert_eq!(tx.count(&Line::query()).await?, 1);
    assert_eq!(tx.get(&Product::query(), item).await?.stock, 9);
    tx.rollback().await?;
    assert_eq!(app.audit_key(Purchase::NAME, id).await?.len(), 1);
    Ok(())
}
