//! A signed carrier message survives a restart between acceptance and work.
use hmac::{Hmac, KeyInit, Mac};
use nuages::{Client, TestResponse, prelude::*, tasks::State};
use serde_json::json;
use sha2::Sha256;
use shop_app::{
    delivery::{self, DeliveryEvent, DeliveryNotice},
    models::*,
};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{Fixture, login};

const HOOK: &str = "/hooks/carrier/";
// Local mock carrier only. Neither the app nor the CLI has a default key.
pub(super) const TEST_KEY: [u8; 32] = [0x15; 32];

pub(super) async fn seed(app: &Application, org: Key<Organization>) -> Result<Key<User>> {
    let operator = app.test_user("carrier").await?.id();
    let auth = app.auth()?;
    auth.set_staff(operator, true).await?;
    auth.set_permission("carriers", "shop.delivery", true)
        .await?;
    auth.set_membership(operator, "carriers", true).await?;
    let seed = delivery::seed_carrier(app, "carrier").await?;
    assert_eq!(seed["organization_id"], json!(org));
    assert_eq!(seed["operator_id"], json!(Key::<User>::new(operator)?));
    assert_eq!(delivery::seed_carrier(app, "carrier").await?, seed);
    Key::<User>::new(operator)
}

async fn send(
    client: &mut Client,
    org: Key<Organization>,
    data: &[u8],
    timestamp: u64,
    body: &[u8],
) -> Result<TestResponse> {
    let mut signer = Hmac::<Sha256>::new_from_slice(&TEST_KEY).unwrap();
    signer.update(format!("v1.demo-carrier.{org}.{timestamp}.").as_bytes());
    signer.update(data);
    let signature = hex::encode(signer.finalize().into_bytes());
    client
        .raw(
            "POST",
            HOOK,
            &[
                ("content-type", "application/json"),
                ("x-shop-signature", &signature),
                ("x-shop-timestamp", &timestamp.to_string()),
            ],
            body,
        )
        .await
}

fn payload(order: Key<Purchase>, status: &str) -> Vec<u8> {
    serde_json::to_vec_pretty(&json!({"event_id":"parcel-458","order_id":order,"status":status}))
        .unwrap()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn history(f: &Fixture, order: Key<Purchase>) -> String {
    format!("/api/organizations/{}/orders/{order}/deliveries/", f.org)
}

pub(super) async fn receive(
    app: &Application,
    f: &Fixture,
    order: Key<Purchase>,
    buyer: &mut Client,
) -> Result<()> {
    let body = payload(order, "shipped");
    let ts = now();
    let mut first = app.client();
    let mut second = app.client();
    let mut changed = body.clone();
    changed.push(b' ');
    send(&mut first, f.org, &body, ts, &changed)
        .await?
        .expect_status(403);
    send(&mut first, f.org, &body, ts - 3600, &body)
        .await?
        .expect_status(403);
    let missing = payload(Key::new(i64::MAX)?, "delivered");
    send(&mut first, f.org, &missing, ts, &missing)
        .await?
        .expect_status(404);
    assert!(app.tasks().list().await?.is_empty());
    let (one, two) = tokio::join!(
        send(&mut first, f.org, &body, ts, &body),
        send(&mut second, f.org, &changed, ts, &changed)
    );
    let replies = [one?.expect_status(204), two?.expect_status(204)];
    for reply in &replies {
        assert!(reply.bytes().is_empty() && reply.header("set-cookie").is_none());
        assert!(
            reply
                .header("x-app-carrier-ms")
                .and_then(|v| v.parse::<u128>().ok())
                .is_some()
        );
    }
    let clash = payload(order, "delivered");
    send(&mut first, f.org, &clash, ts, &clash)
        .await?
        .expect_status(409);
    let mut read = f.tx(app).await?;
    let event = read.one(&DeliveryEvent::query()).await?;
    assert_eq!(event.purchase.id(), order);
    assert_eq!(event.status, "shipped");
    assert_eq!(read.count(&DeliveryNotice::query()).await?, 0);
    let pending = read
        .run(DeliveryEvent::with(|e| e.notice).get(event.id))
        .await?;
    assert!(pending.notice.is_none());
    let history = buyer
        .get(&history(f, order))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(history["items"], json!([]));
    let log = app.audit_key(DeliveryEvent::NAME, event.id).await?;
    assert_eq!(log.len(), 1);
    assert!(
        replies
            .iter()
            .any(|r| r.header("x-request-id") == Some(log[0].request_id.as_str()))
    );
    let tasks = app.tasks().list().await?;
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].state, State::Queued);
    assert_eq!(
        tasks[0].request_id.as_deref(),
        Some(log[0].request_id.as_str())
    );
    Ok(())
}

pub(super) async fn recover(
    app: &Application,
    f: &Fixture,
    order: Key<Purchase>,
    password: &str,
) -> Result<()> {
    let queue = app.tasks();
    let item = queue.list().await?.pop().unwrap();
    let body = payload(order, "shipped");
    let mut sender = app.client();
    app.auth()?
        .set_permission("carriers", "shop.delivery", false)
        .await?;
    send(&mut sender, f.org, &body, now(), &body)
        .await?
        .expect_status(403);
    assert!(queue.run_one().await?);
    let stopped = queue.get(&item.id).await?;
    assert_eq!(stopped.state, State::Stopped);
    let mut read = f.tx(app).await?;
    assert_eq!(read.count(&DeliveryNotice::query()).await?, 0);
    read.rollback().await?;
    app.auth()?
        .set_permission("carriers", "shop.delivery", true)
        .await?;
    // Acknowledging the original receipt does not rerun its stopped job.
    send(&mut sender, f.org, &body, now(), &body)
        .await?
        .expect_status(204);
    assert_eq!(queue.get(&item.id).await?.state, State::Stopped);
    assert!(!queue.run_one().await?);
    queue.replay(&stopped).await?;
    assert!(queue.run_one().await?);
    assert_eq!(queue.get(&item.id).await?.state, State::Done);
    send(&mut sender, f.org, &body, now(), &body)
        .await?
        .expect_status(204);
    assert_eq!(queue.list().await?.len(), 1);
    assert!(!queue.run_one().await?);
    let mut read = f.tx(app).await?;
    let notice = read.one(&DeliveryNotice::query()).await?;
    let notified = read
        .run(DeliveryEvent::with(|e| e.notice).get(notice.event.id()))
        .await?;
    assert_eq!(notified.notice.as_ref().unwrap().id, notice.id);
    let events = app.audit_key(DeliveryNotice::NAME, notice.id).await?;
    assert_eq!(events.len(), 1);
    assert_eq!(Some(&events[0].request_id), item.request_id.as_ref());
    let path = history(f, order);
    let response = login(app, "buyer", password)
        .await?
        .get(&path)
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        response["items"],
        json!([{"id":notice.id, "status":"shipped"}])
    );
    login(app, "peer", password)
        .await?
        .get(&path)
        .await?
        .expect_status(404);
    Ok(())
}
