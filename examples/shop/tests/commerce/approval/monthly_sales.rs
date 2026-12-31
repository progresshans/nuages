//! The service uses UTC instants. Expected boundaries are written independently
//! of the month helper so a fixed-offset approximation fails this test.
use super::{Client, Fixture, top_buyers::order};
use nuages::prelude::*;
use serde_json::json;
use shop_app::{
    models::{Membership, Organization, Purchase},
    orders::Receipt,
};

pub(super) fn march(org: Key<Organization>) -> String {
    format!(
        "/api/organizations/{org}/approvals/monthly-sales/?month=2024-03&time_zone=America%2FNew_York"
    )
}

pub(super) async fn approved_at(
    app: &Application,
    org: Key<Organization>,
    id: Key<Purchase>,
) -> Result<Option<UtcDateTime>> {
    let mut read = app.snapshot().await?;
    read.scope(org)?;
    let order = read.get(&Purchase::query(), id).await?;
    read.commit().await?;
    Ok(order.approved_at)
}

async fn boundaries(
    app: &Application,
    f: &Fixture,
    manager: Key<User>,
) -> Result<Key<Organization>> {
    let mut tx = app.transaction().await?;
    let org = tx
        .insert(vec![
            Organization::SLUG.set("monthly".parse()?),
            Organization::NAME.set("Monthly".into()),
        ])
        .await?
        .id;
    tx.scope(org)?;
    tx.insert(vec![
        Membership::USER.set(Ref::new(manager)),
        Membership::APPROVAL_ROLE.set(Some("approver".into())),
    ])
    .await?;
    tx.insert(vec![Membership::USER.set(Ref::new(f.buyer))])
        .await?;
    let mut rows = vec![
        order(f.buyer, "KRW", 777, 1, Some(manager)), // Undated approval.
        order(f.buyer, "EUR", 999, 2, None),          // Pending, also undated.
    ];
    for (instant, currency, amount) in [
        ("2024-03-01T04:59:59.999999Z", "KRW", 10),
        ("2024-03-01T05:00:00Z", "KRW", 20),
        ("2024-03-15T12:00:00Z", "USD", 9_007_199_254_740_993),
        ("2024-04-01T03:59:59.999999Z", "KRW", 30),
        ("2024-04-01T04:00:00Z", "KRW", 40),
    ] {
        let mut row = order(f.buyer, currency, amount, rows.len() + 1, Some(manager));
        row.push(Purchase::APPROVED_AT.set(Some(instant.parse()?)));
        rows.push(row);
    }
    tx.insert_many(rows).await?;
    tx.commit().await?;
    Ok(org)
}

pub(super) async fn check(
    app: &Application,
    f: &Fixture,
    client: &mut Client,
    manager: Key<User>,
    saved: &Receipt,
    signed_at: UtcDateTime,
) -> Result<()> {
    let org = boundaries(app, f, manager).await?;
    let path = format!("/api/organizations/{org}/approvals/monthly-sales/");
    for query in [
        "month=2024-03",
        "month=2024-13&time_zone=UTC",
        "month=2024-03&time_zone=Fake%2FZone",
    ] {
        client
            .get(&format!("{path}?{query}"))
            .await?
            .expect_status(400);
    }
    let usd = json!({"currency":"USD","orders":"1","total_minor":"9007199254740993"});
    assert_eq!(
        client.get(&march(org)).await?.expect_status(200).json()?,
        json!({"month":"2024-03","time_zone":"America/New_York","undated_orders":"1",
            "items":[{"currency":"KRW","orders":"2","total_minor":"50"},usd]})
    );
    assert_eq!(
        client
            .get(&format!("{path}?month=2024-03&time_zone=UTC"))
            .await?
            .expect_status(200)
            .json()?,
        json!({"month":"2024-03","time_zone":"UTC","undated_orders":"1",
            "items":[{"currency":"KRW","orders":"2","total_minor":"30"},usd]})
    );

    // The same manager's original organization has a real multi-line approval.
    // Derive its month from the persisted time to avoid a clock rollover race.
    let utc = signed_at.to_string();
    let month = &utc[..7];
    let real = format!(
        "/api/organizations/{}/approvals/monthly-sales/?month={month}&time_zone=UTC",
        f.org
    );
    assert_eq!(
        client.get(&real).await?.expect_status(200).json()?,
        json!({"month":month,"time_zone":"UTC","undated_orders":"0",
            "items":[{"currency":saved.currency,"orders":"1","total_minor":saved.total_minor}]})
    );
    Ok(())
}
