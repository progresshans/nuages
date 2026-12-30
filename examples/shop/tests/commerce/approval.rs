//! The reviewer keeps one session across approval, a queued request and
//! revocation. The other organization has its own read-only grant.
mod monthly_sales;
mod top_buyers;

use super::{Fixture, login};
use nuages::{Client, TestResponse, prelude::*};
use serde_json::{Value, json};
use shop_app::{approval, models::*, orders};
use std::time::Duration;

fn detail(org: Key<Organization>, id: Key<Purchase>) -> String {
    format!("/api/organizations/{org}/orders/{id}/approval/")
}

async fn annex_order(
    app: &Application,
    f: &Fixture,
    annex: Key<Organization>,
    product: Key<Product>,
    user: Key<User>,
) -> Result<Key<Purchase>> {
    let mut tx = app.transaction().await?;
    tx.scope(annex)?;
    tx.insert(vec![
        Membership::USER.set(Ref::new(user)),
        Membership::APPROVAL_ROLE.set(Some("viewer".into())),
    ])
    .await?;
    let member = QuerySet::new(Membership::USER.belongs_to(f.peer));
    let peer = tx.one(&member).await?;
    tx.update(
        &member,
        peer.id,
        None,
        vec![Membership::APPROVAL_ROLE.set(Some("approver".into()))],
    )
    .await?;
    tx.commit().await?;

    let input = orders::PlaceOrder {
        idempotency_key: "annex".into(),
        lines: vec![orders::RequestedLine {
            product_id: product,
            quantity: "1".into(),
        }],
    };
    let (other, _) = orders::place(app.command(f.peer).await?, annex, input, None).await?;
    let jobs = app.jobs().unwrap();
    assert!(jobs.deliver_one().await?);
    // Even an approver cannot sign off on their own purchase.
    let own = approval::get(app.command(f.peer).await?, annex, other.id).await?;
    assert!(!own.can_approve);
    let mut cmd = app.command(f.peer).await?;
    assert!(matches!(
        approval::approve(&mut cmd, annex, own.id, &own.approval_version).await,
        Err(Error::Forbidden)
    ));
    cmd.rollback().await?;
    Ok(other.id)
}

async fn signed(
    app: &Application,
    org: Key<Organization>,
    id: Key<Purchase>,
    user: Key<User>,
    response: &TestResponse,
) -> Result<UtcDateTime> {
    let mut read = app.snapshot().await?;
    read.scope(org)?;
    let order = read.get(&QuerySet::new(Filter::all()), id).await?;
    assert_eq!(order.approved_by, Some(Ref::new(user)));
    read.commit().await?;
    let history = app.audit_key(Purchase::NAME, id).await?;
    assert_eq!(history.len(), 2);
    let event = &history[1];
    assert_eq!(event.action, "shop.order_approved");
    assert_eq!(event.actor_id, user.to_string());
    assert_eq!(event.version, Some(2));
    assert_eq!(event.fields, ["approved_by", "approved_at"]);
    assert_eq!(
        Some(event.request_id.as_str()),
        response.header("x-request-id")
    );
    assert_eq!(
        event.scope,
        AuditScope::Organization {
            table: Organization::TABLE.into(),
            key: org.into()
        }
    );
    Ok(order.approved_at.expect("approval time"))
}

async fn revoke(
    app: &Application,
    f: &Fixture,
    user: Key<User>,
    client: &mut Client,
    path: &str,
    version: &str,
) -> Result<()> {
    let mut tx = f.tx(app).await?;
    let members = QuerySet::new(Membership::USER.belongs_to(user));
    let member = tx.one(&members).await?;
    tx.update(
        &members,
        member.id,
        None,
        vec![Membership::ACTIVE.set(false)],
    )
    .await?;
    // Poll the actual HTTP request before releasing the write lock. A
    // pre-existing session cannot turn the old form into a durable grant.
    let request = client.post_json(path, json!({"approval_version":version}));
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(Duration::from_millis(60), &mut request)
            .await
            .is_err()
    );
    tx.commit().await?;
    tokio::time::timeout(Duration::from_secs(10), request)
        .await
        .map_err(|_| Error::Timeout)??
        .expect_status(404);
    Ok(())
}

#[cfg(feature = "html")]
async fn page(client: &mut Client, api: &str, version: &str) -> Result<()> {
    let html = client
        .get(api.strip_prefix("/api").unwrap())
        .await?
        .expect_status(200);
    assert!(html.text()?.contains("name=\"approval_version\""));
    assert!(html.text()?.contains(version));
    assert!(html.text()?.contains("name=\"csrf\""));
    Ok(())
}

pub(super) async fn check(
    app: &Application,
    f: &Fixture,
    buyer: &mut Client,
    annex: Key<Organization>,
    product: Key<Product>,
    password: &str,
) -> Result<()> {
    let reviewer = app
        .auth()?
        .create_user("reviewer", password)
        .await?
        .key_for::<User>()
        .unwrap();
    assert_eq!(approval::seed_approver(app, "reviewer").await?, f.org);
    let other = annex_order(app, f, annex, product, reviewer).await?;
    let mut client = login(app, "reviewer", password).await?;
    let a = format!("/api/organizations/{}/approvals/", f.org);
    let b = format!("/api/organizations/{annex}/approvals/");
    buyer.get(&a).await?.expect_status(404);
    let report = format!("{a}top-buyers/");
    let sales = monthly_sales::march(f.org);
    app.client().get(&sales).await?.expect_status(401);
    buyer.get(&sales).await?.expect_status(404);
    client
        .get(&monthly_sales::march(annex))
        .await?
        .expect_status(404);
    app.client().get(&report).await?.expect_status(401);
    buyer.get(&report).await?.expect_status(404);
    client
        .get(&format!("{b}top-buyers/"))
        .await?
        .expect_status(404);
    assert_eq!(
        client.get(&report).await?.expect_status(200).json()?,
        json!({"items":[]})
    );
    let pending = client.get(&a).await?.expect_status(200).json()?;
    let local_count = f.counts(app).await?.0;
    assert_eq!(pending["pending_count"], local_count.to_string());
    assert!(
        pending["items"].as_array().unwrap().iter().all(|row| {
            row["organization_id"] == f.org.to_string() && row["can_approve"] == true
        })
    );
    let viewing = client.get(&b).await?.expect_status(200).json()?;
    assert_eq!(viewing["pending_count"], "1");
    let foreign = detail(annex, other);
    let read_only = client.get(&foreign).await?.expect_status(200).json()?;
    assert_eq!(viewing["items"], json!([read_only]));
    assert_eq!(read_only["can_approve"], false);
    client.get(&detail(f.org, other)).await?.expect_status(404);

    let receipts = orders::list(app.command(f.buyer).await?, f.org, 1).await?;
    let saved = receipts.items.iter().find(|order| order.has_image).unwrap();
    let path = detail(f.org, saved.id);
    let monitor = format!("/api/organizations/{}/order-requests/{}/", f.org, saved.id);
    let before = buyer.get(&monitor).await?.expect_status(200);
    assert_eq!(before.json()?, json!({"id":saved.id, "approved":false}));
    let tag = before.header("etag").unwrap();
    let check = [("If-None-Match", tag)];
    buyer
        .raw("GET", &monitor, &check, &[])
        .await?
        .expect_status(304);
    // The approver has an independent capability to review this order,
    // never to read or revalidate the buyer's own progress representation.
    client
        .raw("GET", &monitor, &check, &[])
        .await?
        .expect_status(404);
    let original = client.get(&path).await?.expect_status(200).json()?;
    assert_eq!(original["total_minor"], saved.total_minor);
    let version = original["approval_version"].as_str().unwrap();
    for field in [
        "buyer",
        "approved_by",
        "approved_at",
        "lines",
        "key_hash",
        "request_hash",
        "has_image",
    ] {
        assert!(original.get(field).is_none());
    }
    let receipt = format!("/api/organizations/{}/orders/{}/", f.org, saved.id);
    client.get(&receipt).await?.expect_status(404);
    client
        .get(&format!("{receipt}image/"))
        .await?
        .expect_status(404);
    let input = json!({"approval_version":version});
    client
        .post_json(&foreign, input.clone())
        .await?
        .expect_status(403);
    client
        .post_json(
            &path,
            json!({"approval_version":version, "approved_by":reviewer}),
        )
        .await?
        .expect_status(422);
    client
        .post_json(
            &path,
            json!({"approval_version":read_only["approval_version"]}),
        )
        .await?
        .expect_status(409);
    // Previously issued values are opaque to clients. An old representation
    // still reaches the authorized stale-version check.
    let stale = client
        .post_json(&path, json!({"approval_version":"old"}))
        .await?
        .expect_status(409);
    assert_eq!(stale.json()?["code"], "stale_version");
    #[cfg(feature = "html")]
    {
        client
            .get(a.strip_prefix("/api").unwrap())
            .await?
            .expect_status(200);
        page(&mut client, &path, version).await?;
        let view = foreign.strip_prefix("/api").unwrap();
        let html = client.get(view).await?.expect_status(200);
        assert!(!html.text()?.contains("name=\"approval_version\""));
        client
            .post_form(view, &[("approval_version", version)])
            .await?
            .expect_status(403);
    }
    #[cfg(not(feature = "html"))]
    client
        .get(path.strip_prefix("/api").unwrap())
        .await?
        .expect_status(404);

    // A required second audit targets a purchase outside the command's
    // scope. Even a caller catching its error cannot commit the first
    // approval, its successful audit, or the queued notification.
    let mut cmd = app.command(reviewer).await?;
    assert!(
        approval::approve(&mut cmd, f.org, saved.id, version)
            .await?
            .approved
    );
    assert!(matches!(
        cmd.record(other, "shop.batch_verified", &[], 1, true).await,
        Err(Error::NotFound)
    ));
    assert!(cmd.commit().await.is_err());
    assert_eq!(
        monthly_sales::approved_at(app, f.org, saved.id).await?,
        None
    );
    assert_eq!(app.audit_key(Purchase::NAME, saved.id).await?.len(), 1);
    let jobs = app.jobs().unwrap();
    assert!(!jobs.deliver_one().await?);
    assert_eq!(
        client.get(&path).await?.expect_status(200).json()?,
        original
    );

    let result = client
        .post_json(&path, input.clone())
        .await?
        .expect_status(200);
    let signed_at = signed(app, f.org, saved.id, reviewer, &result).await?;
    let approved = result.json()?;
    assert_eq!(approved["approved"], true);
    let after = buyer
        .raw("GET", &monitor, &check, &[])
        .await?
        .expect_status(200);
    assert_ne!(after.header("etag"), Some(tag));
    assert_eq!(after.json()?, json!({"id":saved.id, "approved":true}));
    let summary = json!({"items":[{
        "currency":saved.currency,
        "buyer_id":f.buyer,
        "orders":"1",
        "total_minor":saved.total_minor
    }]});
    assert_eq!(
        client.get(&report).await?.expect_status(200).json()?,
        summary
    );
    // The same approver, buyer and currency exist in both organizations.
    top_buyers::exercise(app, f, &mut client, reviewer, password).await?;
    assert_eq!(
        client.get(&report).await?.expect_status(200).json()?,
        summary
    );
    assert_eq!(approved["can_approve"], false);
    assert_ne!(approved["approval_version"], version);
    let stale = client.post_json(&path, input).await?.expect_status(409);
    assert_eq!(stale.json()?["code"], "stale_version");
    let repeat = client
        .post_json(
            &path,
            json!({"approval_version":approved["approval_version"]}),
        )
        .await?
        .expect_status(409);
    assert_eq!(repeat.json()?["code"], "already_approved");
    assert_eq!(
        monthly_sales::approved_at(app, f.org, saved.id).await?,
        Some(signed_at)
    );
    monthly_sales::check(app, f, &mut client, reviewer, saved, signed_at).await?;
    let refreshed = client.get(&a).await?.expect_status(200).json()?;
    assert_eq!(refreshed["pending_count"], (local_count - 1).to_string());
    assert!(
        !refreshed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == original["id"])
    );
    assert_eq!(
        orders::get(app.command(f.buyer).await?, f.org, saved.id).await?,
        *saved
    );

    let mut remaining = refreshed["items"].as_array().unwrap().iter();
    let target = |row: &Value| {
        row["id"]
            .as_str()
            .unwrap()
            .parse::<Key<Purchase>>()
            .unwrap()
    };
    #[cfg(feature = "html")]
    let html_id = {
        client
            .post_form(
                path.strip_prefix("/api").unwrap(),
                &[("approval_version", version)],
            )
            .await?
            .expect_status(409);
        let row = remaining.next().unwrap();
        let html_id = target(row);
        let api = detail(f.org, html_id);
        let version = row["approval_version"].as_str().unwrap();
        page(&mut client, &api, version).await?;
        let url = api.strip_prefix("/api").unwrap();
        let response = client
            .post_form(url, &[("approval_version", version)])
            .await?
            .expect_status(303);
        assert_eq!(response.header("location"), Some(url));
        signed(app, f.org, html_id, reviewer, &response).await?;
        assert!(
            !client
                .get(url)
                .await?
                .expect_status(200)
                .text()?
                .contains("name=\"approval_version\"")
        );
        html_id
    };
    let row = remaining.next().unwrap();
    let id = target(row);
    let old = detail(f.org, id);
    let version = row["approval_version"].as_str().unwrap();
    #[cfg(feature = "html")]
    page(&mut client, &old, version).await?;
    revoke(app, f, reviewer, &mut client, &old, version).await?;
    client.get(&a).await?.expect_status(404);
    client.get(&report).await?.expect_status(404);
    client
        .get(&monthly_sales::march(f.org))
        .await?
        .expect_status(404);
    client.get(&old).await?.expect_status(404);
    #[cfg(feature = "html")]
    {
        let url = old.strip_prefix("/api").unwrap();
        client.get(url).await?.expect_status(404);
        client
            .post_form(url, &[("approval_version", version)])
            .await?
            .expect_status(404);
    }
    assert!(matches!(
        approval::seed_approver(app, "reviewer").await,
        Err(Error::Duplicate)
    ));
    let mut cmd = app.command(reviewer).await?;
    assert!(matches!(
        approval::approve(&mut cmd, f.org, id, version).await,
        Err(Error::NotFound)
    ));
    cmd.rollback().await?;
    assert_eq!(app.audit_key(Purchase::NAME, id).await?.len(), 1);
    assert_eq!(client.get(&b).await?.expect_status(200).json()?, viewing);
    client
        .post_json(
            &foreign,
            json!({"approval_version":read_only["approval_version"]}),
        )
        .await?
        .expect_status(403);
    assert_eq!(app.audit_key(Purchase::NAME, other).await?.len(), 1);

    // Notices attest to already committed decisions, even after revocation.
    let decisions = [
        saved.id,
        #[cfg(feature = "html")]
        html_id,
    ];
    for _ in &decisions {
        assert!(jobs.deliver_one().await?);
    }
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    let approved: Vec<_> = notices
        .iter()
        .filter(|n| n.action == "shop.order_approved")
        .collect();
    assert_eq!(approved.len(), decisions.len());
    assert!(
        approved
            .iter()
            .all(|n| n.resource == Purchase::NAME && n.version == 2)
    );
    for id in decisions {
        assert!(approved.iter().any(|n| n.object_id == id.to_string()));
    }
    Ok(())
}
