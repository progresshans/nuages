use nuages::prelude::*;
use shop_app::{
    models::*,
    orders::{self, PlaceOrder, Receipt, RequestedLine},
};

use super::{Fixture, product};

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
