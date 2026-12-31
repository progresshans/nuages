//! A buyer can order in one organization and only browse another. Keep the
//! same session while an operator changes the first membership.
use super::Fixture;
use nuages::{Client, prelude::*};
use serde_json::json;
use shop_app::{
    models::*,
    orders::{self, PlaceOrder, RequestedLine},
};
use std::time::Duration;

async fn active_members(
    app: &Application,
    user: Key<User>,
    org: Key<Organization>,
) -> Result<(bool, i64)> {
    let mut cmd = app.command(user).await?;
    let member = cmd
        .membership(org, Membership::USER, Membership::ACTIVE)
        .await?;
    assert_eq!(member.user.id(), user);
    assert_eq!(member.organization.id(), org);
    let count = cmd
        .aggregate(
            &QuerySet::new(Membership::ACTIVE.eq(true)),
            Membership::ID.count(),
        )
        .await?;
    cmd.commit().await?;
    Ok((member.can_order, count))
}

pub(super) async fn other_organization(
    app: &Application,
    f: &Fixture,
    buyer: &mut Client,
    annex: Key<Organization>,
    product: Key<Product>,
) -> Result<()> {
    let mut tx = app.transaction().await?;
    tx.scope(annex)?;
    tx.insert(vec![
        Membership::USER.set(Ref::new(f.buyer)),
        Membership::CAN_ORDER.set(false),
    ])
    .await?;
    tx.commit().await?;
    assert_eq!(active_members(app, f.buyer, f.org).await?, (true, 2));
    assert_eq!(active_members(app, f.buyer, annex).await?, (false, 2));
    // A valid membership in a second organization must not broaden the
    // active command's locks or its conditional UPDATE.
    let mut scoped = app.command(f.buyer).await?;
    scoped
        .membership(f.org, Membership::USER, Membership::ACTIVE)
        .await?;
    scoped
        .run(async {
            let products = Product::query().for_update();
            let locked = products.get([f.pen, f.notebook]).await?;
            assert_eq!((locked[0].id, locked[1].id), (f.pen, f.notebook));
            assert!(matches!(
                products.get([f.notebook, product]).await,
                Err(Error::NotFound)
            ));
            let foreign = Product::filter(|p| p.id.eq(product));
            assert_eq!(foreign.update_where(|p| p.stock.set(0)).await?, 0);
            Ok(())
        })
        .await?;
    let path = format!("/api/organizations/{annex}");
    buyer
        .get(&format!("{path}/products/{product}/"))
        .await?
        .expect_status(200);
    buyer
        .post_json(
            &format!("{path}/orders/"),
            json!({
                "idempotency_key":"viewer_cart",
                "lines":[{"product_id":product,"quantity":"1"}]
            }),
        )
        .await?
        .expect_status(403);

    let mut cmd = app.command(f.buyer).await?;
    cmd.membership(annex, Membership::USER, Membership::ACTIVE)
        .await?;
    assert!(matches!(
        cmd.membership(f.org, Membership::USER, Membership::ACTIVE)
            .await,
        Err(Error::Forbidden)
    ));
    assert!(cmd.organization().is_none());
    assert!(matches!(
        cmd.count(&QuerySet::<Product>::new(Filter::all())).await,
        Err(Error::Storage)
    ));
    assert!(matches!(cmd.commit().await, Err(Error::Storage)));

    // A rollback can release the membership lock. It must not leave the
    // organization authorized on a surrounding command.
    let mut cmd = app.command(f.buyer).await?;
    let inner = cmd
        .savepoint(async |inner| {
            inner
                .membership(f.org, Membership::USER, Membership::ACTIVE)
                .await?;
            Err::<(), _>(Error::Conflict("cancel"))
        })
        .await;
    assert!(matches!(inner, Err(Error::Conflict("cancel"))));
    assert!(matches!(cmd.commit().await, Err(Error::Storage)));
    Ok(())
}

pub(super) async fn revoke_while_order_waits(
    app: &Application,
    f: &Fixture,
    id: Key<Membership>,
) -> Result<()> {
    let members = QuerySet::new(Membership::USER.belongs_to(f.buyer));
    let mut tx = f.tx(app).await?;
    tx.update(&members, id, None, vec![Membership::CAN_ORDER.set(true)])
        .await?;
    tx.commit().await?;
    let before = f.counts(app).await?;
    let stock = f.stock(app, f.notebook).await?;

    let mut revoke = f.tx(app).await?;
    revoke
        .update(&members, id, None, vec![Membership::ACTIVE.set(false)])
        .await?;
    let cart = PlaceOrder {
        idempotency_key: "queued-order".into(),
        lines: vec![RequestedLine {
            product_id: f.notebook,
            quantity: "1".into(),
        }],
    };
    let order = async { orders::place(app.command(f.buyer).await?, f.org, cart, None).await };
    tokio::pin!(order);
    // SQLite waits for BEGIN IMMEDIATE. The servers wait on the locked
    // membership. Keep the same future alive after the first wait.
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut order)
            .await
            .is_err()
    );
    revoke.commit().await?;
    let result = tokio::time::timeout(Duration::from_secs(10), order)
        .await
        .map_err(|_| Error::Timeout)?;
    assert!(matches!(result, Err(Error::NotFound)));
    assert_eq!(f.counts(app).await?, before);
    assert_eq!(f.stock(app, f.notebook).await?, stock);
    Ok(())
}

pub(super) async fn after_revocation(
    app: &Application,
    f: &Fixture,
    buyer: &mut Client,
    annex: Key<Organization>,
    receipt: Key<Purchase>,
) -> Result<()> {
    // A trusted management caller still needs the actor's active row.
    // Neither a previously selected scope nor a savepoint can mask denial.
    let mut cmd = app.command(f.buyer).await?;
    cmd.scope(f.org)?;
    let result = cmd
        .savepoint(async |inner| {
            inner
                .membership(f.org, Membership::USER, Membership::ACTIVE)
                .await
        })
        .await;
    assert!(matches!(result, Err(Error::NotFound)));
    assert!(cmd.organization().is_none());
    let all = QuerySet::<Product>::new(Filter::all());
    assert!(matches!(
        cmd.aggregate(&all, Product::STOCK.sum()).await,
        Err(Error::Storage)
    ));
    assert!(matches!(
        cmd.update(&all, f.notebook, None, vec![Product::STOCK.set(0)])
            .await,
        Err(Error::Storage)
    ));
    assert!(matches!(
        cmd.record(receipt, "reissue", &[], 2, true).await,
        Err(Error::Storage)
    ));
    assert!(matches!(cmd.scope(annex), Err(Error::Storage)));
    assert!(matches!(cmd.commit().await, Err(Error::Storage)));
    assert_eq!(app.audit_key(Purchase::NAME, receipt).await?.len(), 1);
    assert!(!app.jobs().unwrap().deliver_one().await?);

    assert_eq!(active_members(app, f.peer, f.org).await?, (true, 1));
    assert_eq!(active_members(app, f.buyer, annex).await?, (false, 2));
    let visible = buyer
        .get(&format!("/api/organizations/{annex}/products/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(visible["items"].as_array().unwrap().len(), 1);
    Ok(())
}
