use nuages::prelude::*;
use shop_app::{
    models::*,
    orders::{self, PlaceOrder, Receipt, RequestedLine},
};

use super::{Fixture, product};

// Two buyers, two browsers each. Each buyer repeats a normalized cart under
// the same key, and both want the final unit. Use a fresh organization so
// counting every receipt, line and notification also catches partial writes.
pub(super) async fn http_race(app: &Application) -> Result<()> {
    use serde_json::json;
    let a = app.test_user("cart_left").await?;
    let b = app.test_user("cart_right").await?;
    let mut tx = app.transaction().await?;
    let org = tx
        .insert(vec![
            Organization::SLUG.set("last-item".into()),
            Organization::NAME.set("Last Item".into()),
        ])
        .await?
        .id;
    tx.scope(org)?;
    for actor in [a.id(), b.id()] {
        tx.insert(vec![
            Membership::USER.set(Ref::new(Key::<User>::new(actor)?)),
            Membership::CAN_ORDER.set(true),
        ])
        .await?;
    }
    let regular = tx.insert(product("REGULAR", 8, 30, "KRW")).await?.id;
    let last = tx.insert(product("LAST", 1, 10, "KRW")).await?.id;
    tx.commit().await?;
    let mut left = a.login().await?;
    let mut left_replay = a.login().await?;
    let mut right = b.login().await?;
    let mut right_replay = b.login().await?;
    let path = format!("/api/organizations/{org}/orders/");
    let one = json!({"product_id":last, "quantity":"1"});
    let two = json!({"product_id":regular, "quantity":"2"});
    let forward = json!({"idempotency_key":"final", "lines":[one, two]});
    let reverse = json!({"idempotency_key":"final", "lines":[two, one]});
    let (x, y, z, w) = tokio::join!(
        left.post_json(&path, forward.clone()),
        left_replay.post_json(&path, reverse.clone()),
        right.post_json(&path, reverse),
        right_replay.post_json(&path, forward),
    );
    let mut pairs = [[x?, y?], [z?, w?]];
    for pair in &mut pairs {
        pair.sort_by_key(|r| r.status());
    }
    pairs.sort_by_key(|pair| pair[0].status());
    let [[replay, created], denied] = pairs;
    let receipt = created.expect_status(201).json()?;
    assert_eq!(replay.expect_status(200).json()?, receipt);
    assert_eq!(receipt["total_minor"], "70");
    for response in denied {
        assert_eq!(
            response.expect_status(409).json()?["code"],
            "insufficient_stock"
        );
    }
    let mut tx = app.snapshot().await?;
    tx.scope(org)?;
    let order = tx.one(&Purchase::query()).await?;
    assert_eq!(receipt["id"], order.id.to_string());
    assert_eq!(tx.count(&Line::query()).await?, 2);
    assert_eq!(tx.get(&Product::query(), regular).await?.stock, 6);
    assert_eq!(tx.get(&Product::query(), last).await?.stock, 0);
    tx.commit().await?;
    let records = app.audit_key(Purchase::NAME, order.id).await?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].actor_id, order.buyer.id().to_string());
    let jobs = app.jobs().ok_or(Error::Internal)?;
    while jobs.deliver_one().await? {}
    let notices = jobs.notifications().await?;
    assert_eq!(
        notices
            .iter()
            .filter(|n| n.resource == Purchase::NAME && n.object_id == order.id.to_string())
            .count(),
        1
    );
    Ok(())
}

async fn place(
    app: &Application,
    f: &Fixture,
    user: Key<User>,
    key: &str,
    products: &[Key<Product>],
) -> Result<(Receipt, bool)> {
    let request = PlaceOrder {
        idempotency_key: key.to_owned(),
        lines: products
            .iter()
            .map(|&id| RequestedLine {
                product_id: id,
                quantity: "1".into(),
            })
            .collect(),
    };
    orders::place(app.command(user).await?, f.org, request, None).await
}

pub(super) async fn check(app: &Application, f: &Fixture) -> Result<()> {
    // Two equivalent carts with the same key and actor race on independent
    // commands. They must receive one immutable receipt and one stock change.
    let forward = [f.notebook, f.pen];
    let reverse = [f.pen, f.notebook];
    let (a, b) = tokio::join!(
        place(app, f, f.buyer, "parallel", &forward),
        place(app, f, f.buyer, "parallel", &reverse),
    );
    let (a, first) = a?;
    let (b, second) = b?;
    assert_ne!(first, second);
    assert_eq!(a, b);
    assert_eq!(f.stock(app, f.notebook).await?, 4);
    assert_eq!(f.stock(app, f.pen).await?, 9);
    assert_eq!(app.audit("shop.Purchase", a.id.get()).await?.len(), 1);

    // The same textual key belongs to a different namespace for another buyer.
    let (peer, created) = place(app, f, f.peer, "parallel", &reverse).await?;
    assert!(created && peer.id != a.id);
    assert_eq!(f.counts(app).await?, (3, 6));
    let own = orders::list(app.command(f.buyer).await?, f.org, 1).await?;
    assert_eq!(own.items.len(), 2);
    assert_eq!(own.items[0], a);
    assert_eq!(own.items[1].total_minor, "16800");

    let mut tx = f.tx(app).await?;
    let regular = tx
        .insert::<Product>(product("BUNDLE", 5, 25, "KRW"))
        .await?;
    let last = tx
        .insert::<Product>(product("LAST", 1, 9_007_199_254_740_993, "KRW"))
        .await?;
    tx.commit().await?;
    // Distinct buyers do not share a membership lock. Both need the
    // scarce item, but submit their overlapping baskets in opposite order.
    let forward = [regular.id, regular.id, last.id];
    let reverse = [last.id, regular.id, regular.id];
    let (a, b) = tokio::join!(
        place(app, f, f.buyer, "last-writer", &forward),
        place(app, f, f.peer, "last-peer", &reverse),
    );
    let winner = match (a, b) {
        (Ok((receipt, true)), Err(Error::Conflict("insufficient_stock")))
        | (Err(Error::Conflict("insufficient_stock")), Ok((receipt, true))) => receipt,
        (Err(e), _) | (_, Err(e)) => return Err(e),
        _ => panic!("exactly one purchase must reserve the last unit"),
    };
    assert_eq!(winner.total_minor, "9007199254741043");
    assert_eq!(winner.lines[0].product_id, regular.id);
    assert_eq!(winner.lines[0].quantity, "2");
    assert_eq!(winner.lines[1].product_id, last.id);
    assert_eq!(f.stock(app, regular.id).await?, 3);
    assert_eq!(f.stock(app, last.id).await?, 0);
    assert_eq!(f.counts(app).await?, (4, 8));
    assert_eq!(app.audit("shop.Purchase", winner.id.get()).await?.len(), 1);
    let jobs = app.jobs().ok_or(Error::Internal)?;
    for _ in 0..3 {
        assert!(jobs.deliver_one().await?);
    }
    assert!(!jobs.deliver_one().await?);
    assert_eq!(jobs.notifications().await?.len(), 4);

    // One normalized product uses the same amount and replay contract.
    let (single, created) = place(app, f, f.buyer, "single", &[regular.id, regular.id]).await?;
    assert!(created);
    assert_eq!(single.lines.len(), 1);
    assert_eq!(single.total_minor, "50");
    assert_eq!(f.stock(app, regular.id).await?, 1);
    let (replayed, created) = place(app, f, f.buyer, "single", &[regular.id, regular.id]).await?;
    assert!(!created);
    assert_eq!(single, replayed);
    assert_eq!(f.stock(app, regular.id).await?, 1);
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    Ok(())
}
