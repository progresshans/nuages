//! Exercise the personal report after checkout, a catalog change and approval.
use nuages::{Client, prelude::*};
use serde_json::json;
use shop_app::models::*;

use super::{Fixture, login, product};

async fn request_approval(
    app: &Application,
    f: &Fixture,
    peer: &mut Client,
    buyer: &mut Client,
    cart: &serde_json::Value,
) -> Result<()> {
    let path = format!("/api/organizations/{}/order-requests/", f.org);
    let submit = peer
        .post_json(&path, cart.clone())
        .await?
        .expect_status(202)
        .json()?;
    let id = submit["id"].as_str().unwrap();
    let monitor = format!("{path}{id}/");
    assert_eq!(submit, json!({"id": id, "status_url":monitor}));
    assert_eq!(
        peer.get(&monitor).await?.expect_status(200).json()?,
        json!({"id":id,"approved":false})
    );
    app.client().get(&monitor).await?.expect_status(401);
    buyer.get(&monitor).await?.expect_status(404);
    assert_eq!(
        peer.post_json(&path, cart.clone())
            .await?
            .expect_status(200)
            .json()?,
        submit
    );
    let mut conflict = cart.clone();
    conflict["lines"][0]["quantity"] = json!("1");
    peer.post_json(&path, conflict).await?.expect_status(409);
    assert_eq!(
        app.audit("shop.Purchase", id.parse().unwrap()).await?.len(),
        1
    );
    Ok(())
}

pub(super) async fn check(
    app: &Application,
    f: &Fixture,
    buyer: &mut Client,
    annex: Key<Organization>,
    password: &str,
) -> Result<()> {
    let path = format!("/api/organizations/{}/spending/", f.org);
    let action = format!("{path}acknowledge/");
    let other = format!("/api/organizations/{annex}/spending/");
    app.client().get(&path).await?.expect_status(401);
    // Reading the same organization as another active buyer does not grant
    // access to that buyer's expenses. The other organization has no own rows.
    let original = buyer.get(&path).await?.expect_status(200).json()?;
    let empty = buyer
        .get(&format!("{path}?page=999"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(
        empty,
        json!({"totals":original["totals"], "items":[], "page":999, "has_next":false})
    );
    let history = buyer
        .get(&format!("/api/organizations/{}/orders/", f.org))
        .await?
        .expect_status(200)
        .json()?;
    let receipts = history["items"].as_array().unwrap();
    let total: i64 = receipts
        .iter()
        .map(|r| r["total_minor"].as_str().unwrap().parse::<i64>().unwrap())
        .sum();
    assert_eq!(
        original["totals"],
        json!([
            {"currency":"KRW","orders":receipts.len().to_string(),"total_minor":total.to_string()}
        ])
    );
    let saved = original["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["total_minor"] == "16800")
        .unwrap();
    assert_eq!(saved["units"], "5");
    assert_eq!(
        saved["products"],
        json!([
            {"id":f.notebook,"name":"New notebook"},
            {"id":f.pen,"name":"Gel Pen"}
        ])
    );
    assert_eq!(
        buyer.get(&other).await?.expect_status(200).json()?,
        json!({"totals":[],"items":[],"page":1,"has_next":false})
    );

    let mut peer = login(app, "peer", password).await?;
    let foreign = peer.get(&other).await?.expect_status(200).json()?;
    assert_eq!(
        foreign["totals"],
        json!([
            {"currency":"KRW","orders":"1","total_minor":"9007199254740993"}
        ])
    );
    let mut tx = f.tx(app).await?;
    let item = tx.insert(product("Dollar", 5, 10, "USD")).await?;
    tx.commit().await?;
    let mut receipts = Vec::new();
    for (index, units) in ["2", "2", "1"].into_iter().enumerate() {
        let order = json!({
            "idempotency_key":format!("usd-{index}"),
            "lines":[{"product_id":item.id,"quantity":units}]
        });
        // A first submission to the short approval endpoint is a replay
        // through ordinary checkout. Both share one stock reservation.
        let status = if index == 0 {
            request_approval(app, f, &mut peer, buyer, &order).await?;
            200
        } else {
            201
        };
        receipts.push(
            peer.post_json(&format!("/api/organizations/{}/orders/", f.org), order)
                .await?
                .expect_status(status)
                .json()?,
        );
    }
    // Exercise both representations of an unchecked purchase in one batch.
    let id = &receipts[0]["id"];
    let order = id.as_str().unwrap().parse::<Key<Purchase>>()?;
    let mut tx = f.tx(app).await?;
    tx.update(
        &QuerySet::new(Filter::all()),
        order,
        None,
        vec![Purchase::BUYER_ACKNOWLEDGED.set(Some(false))],
    )
    .await?;
    tx.commit().await?;
    let before = peer.get(&path).await?.expect_status(200).json()?;
    assert_eq!(before["totals"].as_array().unwrap().len(), 2);
    assert_eq!(
        before["totals"][1],
        json!({"currency":"USD","orders":"3","total_minor":"50"})
    );
    let usd: Vec<_> = before["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["currency"] == "USD")
        .collect();
    assert_eq!(usd.len(), 3);
    for ((expense, receipt), rank) in usd.into_iter().zip(&receipts).zip(["1", "1", "3"]) {
        assert_eq!(
            *expense,
            json!({
                "id":receipt["id"],"currency":"USD","rank":rank,"total_minor":receipt["total_minor"],
                "units":receipt["lines"][0]["quantity"],"products":[{"id":item.id,"name":"Dollar"}],
                "acknowledged":false
            })
        );
    }
    for invalid in [
        json!({"order_ids":[]}),
        json!({"order_ids":vec![id;21]}),
        json!({"order_ids":[id,"0"]}),
        json!({"order_ids":[id],"buyer":f.buyer}),
    ] {
        peer.post_json(&action, invalid).await?.expect_status(422);
    }
    // Submit valid, repeated, another buyer's and another organization's
    // keys together. No response should distinguish the two hidden records.
    let selected =
        json!({"order_ids":[id,id,receipts[1]["id"],saved["id"],foreign["items"][0]["id"]]});
    for updated in ["2", "0"] {
        let result = peer
            .post_json(&action, selected.clone())
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(result, json!({"updated":updated}));
    }
    let mut expected = before;
    for row in expected["items"].as_array_mut().unwrap() {
        if row["currency"] == "USD" && row["rank"] == "1" {
            row["acknowledged"] = true.into();
        }
    }
    assert_eq!(peer.get(&path).await?.expect_status(200).json()?, expected);
    assert_eq!(buyer.get(&path).await?.expect_status(200).json()?, original);
    assert_eq!(peer.get(&other).await?.expect_status(200).json()?, foreign);
    let receipt = format!("/api/organizations/{}/orders/{order}/", f.org);
    assert_eq!(
        peer.get(&receipt).await?.expect_status(200).json()?,
        receipts[0]
    );
    assert_eq!(app.audit_key(Purchase::NAME, order).await?.len(), 1);
    Ok(())
}
