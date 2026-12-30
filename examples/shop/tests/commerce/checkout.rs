use image::{ColorType, ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
use nuages::{Client, TestResponse, dto, prelude::*};
use serde_json::{Value, json};
use shop_app::{catalog, models::*, orders, spending};

use super::{Fixture, ORIGIN, product};

#[cfg(feature = "html")]
pub(super) mod browser;

fn png(red: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let pixels = RgbaImage::from_pixel(3, 2, Rgba([red, 11, 7, 255]));
    PngEncoder::new(&mut out)
        .write_image(pixels.as_raw(), 3, 2, ColorType::Rgba8.into())
        .unwrap();
    out
}

async fn upload(
    browser: &mut Client,
    path: &str,
    data: &Value,
    bytes: &[u8],
) -> Result<TestResponse> {
    let csrf = browser.csrf().await?;
    let mut body = format!(
        "--shop\r\nContent-Disposition: form-data; name=\"data\"\r\n\r\n{data}\r\n\
         --shop\r\nContent-Disposition: form-data; name=\"file\"; filename=\"slip.png\"\r\n\
         Content-Type: image/png\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--shop--\r\n");
    browser
        .raw(
            "POST",
            path,
            &[
                ("origin", ORIGIN),
                ("x-csrf-token", &csrf),
                ("content-type", "multipart/form-data; boundary=shop"),
            ],
            &body,
        )
        .await
}

pub(super) struct Saved {
    path: String,
    data: Value,
    photo: Vec<u8>,
    receipt: Value,
    pub(super) id: Key<Purchase>,
}

async fn contracts(buyer: &mut Client) -> Result<()> {
    let spec = buyer
        .get("/openapi.json")
        .await?
        .expect_status(200)
        .json()?;
    let paths = &spec["paths"];
    let checkout = &paths["/api/organizations/{org}/orders/"]["post"];
    assert!(checkout["responses"].get("202").is_none());
    let request = &paths["/api/organizations/{org}/order-requests/"]["post"];
    let accepted = &request["responses"];
    assert!(accepted.get("201").is_none());
    assert_eq!(
        accepted["202"]["content"]["application/json"]["schema"],
        accepted["200"]["content"]["application/json"]["schema"]
    );
    assert_eq!(
        accepted["202"]["content"]["application/json"]["schema"]["properties"]["status_url"]["type"],
        "string"
    );
    let order = &checkout["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(
        order,
        &request["requestBody"]["content"]["application/json"]["schema"]
    );
    let upload = &paths["/api/organizations/{org}/orders/with-image/"]["post"]["requestBody"]["content"]
        ["multipart/form-data"]["schema"]["properties"]["data"];
    assert_eq!(order, upload);
    assert_eq!(order["additionalProperties"], false);
    let lines = &order["properties"]["lines"];
    assert_eq!(lines["minItems"], 1);
    assert_eq!(lines["items"]["additionalProperties"], false);
    let request = &lines["items"]["properties"];
    assert_eq!(request["product_id"]["type"], "string");
    assert_eq!(request["product_id"]["maxLength"], 19);
    assert_eq!(request["quantity"]["type"], "string");
    assert!(request["quantity"]["pattern"].is_string());
    let responses = &checkout["responses"];
    let receipt = &responses["201"]["content"]["application/json"]["schema"];
    assert_eq!(
        receipt,
        &responses["200"]["content"]["application/json"]["schema"]
    );
    let line = &receipt["properties"]["lines"]["items"]["properties"];
    assert_eq!(line["quantity"]["pattern"], request["quantity"]["pattern"]);
    assert_eq!(
        line["product_id"]["pattern"],
        request["product_id"]["pattern"]
    );
    assert_eq!(receipt["properties"]["total_minor"]["type"], "string");
    let report = &paths["/api/organizations/{org}/spending/"]["get"];
    assert_eq!(
        report["responses"]["200"]["content"]["application/json"]["schema"],
        dto::response::<spending::Report>()
    );
    let acknowledge = &paths["/api/organizations/{org}/spending/acknowledge/"]["post"];
    let selection = &acknowledge["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(selection, &dto::request::<spending::Selection>());
    assert_eq!(
        acknowledge["responses"]["200"]["content"]["application/json"]["schema"],
        dto::response::<spending::Acknowledgement>()
    );
    assert!(acknowledge["responses"].get("201").is_none());
    let ids = &selection["properties"]["order_ids"];
    assert_eq!(ids["minItems"], 1);
    assert_eq!(ids["maxItems"], 20);
    assert_eq!(
        ids["items"]["pattern"],
        receipt["properties"]["id"]["pattern"]
    );
    let approval = &paths["/api/organizations/{org}/orders/{id}/approval/"]["post"]["requestBody"]
        ["content"]["application/json"]["schema"];
    assert_eq!(approval["properties"]["approval_version"]["maxLength"], 64);
    assert_eq!(approval["required"], json!(["approval_version"]));
    Ok(())
}

impl Saved {
    pub(super) async fn replay(
        &self,
        app: &Application,
        fixture: &Fixture,
        browser: &mut Client,
    ) -> Result<()> {
        let before = fixture.counts(app).await?;
        let stock = fixture.stock(app, fixture.notebook).await?;
        let response = upload(browser, &self.path, &self.data, &self.photo)
            .await?
            .expect_status(200);
        assert_eq!(response.json()?, self.receipt);
        assert_eq!(fixture.counts(app).await?, before);
        assert_eq!(fixture.stock(app, fixture.notebook).await?, stock);
        assert_eq!(app.audit("shop.Purchase", self.id.get()).await?.len(), 1);
        let image = orders::image(
            app.command(fixture.buyer).await?,
            fixture.org,
            self.id,
            false,
        )
        .await?;
        assert_eq!(image.1, "image/png");
        assert_eq!(
            image::load_from_memory(&image.0)
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0)[0],
            42
        );
        Ok(())
    }
}

pub(super) async fn check(
    app: &Application,
    f: &Fixture,
    buyer: &mut Client,
    peer: &mut Client,
    annex: Key<Organization>,
    foreign: Key<Product>,
) -> Result<Saved> {
    contracts(buyer).await?;
    let path = format!("/api/organizations/{}/orders/", f.org);
    let with_image = format!("{path}with-image/");
    let line =
        |product: Key<Product>, quantity: &str| json!({"product_id":product,"quantity":quantity});
    let key = "stationery-cart";
    let data = json!({"idempotency_key":key, "lines":[line(f.pen,"2"),line(f.notebook,"1"),line(f.notebook,"2")]});
    let normalized = json!({"idempotency_key":key, "lines":[line(f.notebook,"3"),line(f.pen,"2")]});
    let photo = png(42);
    let invalid = json!({"idempotency_key":key, "lines":[line(f.notebook,"0")]});
    let response = buyer.post_json(&path, invalid).await?.expect_status(422);
    assert_eq!(
        response.json()?["errors"][0]["path"],
        json!(["lines", "0", "quantity"])
    );
    let mut bad_line = normalized.clone();
    bad_line["lines"][1]["quantity"] = json!(1);
    for response in [
        buyer.post_json(&path, bad_line.clone()).await?,
        buyer
            .post_json(
                &format!("/api/organizations/{}/order-requests/", f.org),
                bad_line.clone(),
            )
            .await?,
        upload(buyer, &with_image, &bad_line, &photo).await?,
    ] {
        let error = &response.expect_status(422).json()?["errors"][0];
        assert_eq!(error["path"], json!(["lines", "1", "quantity"]));
        assert_eq!(error["code"], "invalid_type");
    }
    // Calling the command directly skips the HTTP schema. A bad quantity or
    // overflowing cart must still reject the entire order before any writes.
    for quantity in [
        "0",
        "+1",
        "01",
        "9223372036854775808",
        "9223372036854775807",
    ] {
        let order = orders::PlaceOrder {
            idempotency_key: key.to_owned(),
            lines: ["1", quantity]
                .map(|value| orders::RequestedLine {
                    product_id: f.notebook,
                    quantity: value.to_owned(),
                })
                .into(),
        };
        let result = orders::place(app.command(f.buyer).await?, f.org, order, None).await;
        let Err(Error::Validation(fields)) = result else {
            panic!("expected a quantity validation error");
        };
        assert_eq!(fields[0].code, "invalid_quantity");
        assert_eq!(fields[0].path, ["lines", "1", "quantity"]);
    }
    let mut forged = normalized.clone();
    forged["buyer"] = json!(f.peer);
    buyer.post_json(&path, forged).await?.expect_status(422);
    upload(buyer, &with_image, &data, b"<svg/>")
        .await?
        .expect_status(415);
    assert_eq!(f.counts(app).await?, (0, 0));

    let result = upload(buyer, &with_image, &data, &photo)
        .await?
        .expect_status(201);
    let receipt = result.json()?;
    let id: Key<Purchase> = receipt["id"].as_str().unwrap().parse()?;
    assert_eq!(receipt["total_minor"], "16800");
    assert_eq!(receipt["currency"], "KRW");
    assert_eq!(receipt["organization_id"], f.org.to_string());
    assert_eq!(receipt["has_image"], true);
    assert_eq!(receipt["lines"].as_array().unwrap().len(), 2);
    assert_eq!(receipt["lines"][0]["quantity"], "3");
    assert_eq!(receipt["lines"][0]["subtotal_minor"], "14400");
    assert_eq!(receipt["lines"][1]["subtotal_minor"], "2400");
    assert!(!result.text()?.contains(key));
    assert_eq!(f.counts(app).await?, (1, 2));
    let _ = catalog::seed(app, "buyer").await?;
    assert_eq!(f.stock(app, f.notebook).await?, 5);
    assert_eq!(f.stock(app, f.pen).await?, 10);

    let detail = format!("{path}{id}/");
    assert_eq!(
        buyer.get(&detail).await?.expect_status(200).json()?,
        receipt
    );
    let listed = buyer.get(&path).await?.expect_status(200).json()?;
    assert_eq!(listed["items"], json!([receipt]));
    assert_eq!(
        peer.get(&path).await?.expect_status(200).json()?["items"],
        json!([])
    );
    peer.get(&detail).await?.expect_status(404);
    for kind in ["image", "thumb"] {
        let url = format!("{detail}{kind}/");
        peer.get(&url).await?.expect_status(404);
        let view = buyer.get(&url).await?.expect_status(200);
        assert_eq!(view.header("content-type"), Some("image/png"));
        assert!(
            view.header("cache-control")
                .is_some_and(|s| s.contains("no-store"))
        );
        assert_eq!(
            image::load_from_memory(view.bytes())
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0)[0],
            42
        );
    }
    for mismatch in [
        buyer.post_json(&path, normalized.clone()).await?,
        upload(buyer, &with_image, &normalized, &png(99)).await?,
        upload(
            buyer,
            &with_image,
            &json!({"idempotency_key":key,"lines":[line(f.pen,"1")]}),
            &photo,
        )
        .await?,
    ] {
        assert_eq!(
            mismatch.expect_status(409).json()?["code"],
            "idempotency_conflict"
        );
    }

    let audit = app.audit("shop.Purchase", id.get()).await?;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].actor_id, f.buyer.to_string());
    assert_eq!(
        audit[0].scope,
        AuditScope::Organization {
            table: Organization::TABLE.into(),
            key: f.org.into()
        }
    );
    assert_eq!(audit[0].action, "shop.order_placed");
    assert_eq!(audit[0].version, Some(1));
    assert_eq!(
        result.header("x-request-id"),
        Some(audit[0].request_id.as_str())
    );
    let jobs = app.jobs().ok_or(Error::Internal)?;
    assert!(jobs.deliver_one().await?);
    assert!(!jobs.deliver_one().await?);
    let notices = jobs.notifications().await?;
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].object_id, id.to_string());
    assert_eq!(notices[0].action, "shop.order_placed");

    // Exercise the real FK rather than relying only on the HTTP scope.
    let mut tx = f.tx(app).await?;
    let cross = tx
        .insert::<Line>(vec![
            Line::PURCHASE.set(Ref::new(id)),
            Line::PRODUCT.set(Ref::new(foreign)),
            Line::NAME.set("foreign".into()),
            Line::CODE.set("OTHER".into()),
            Line::CURRENCY.set("KRW".into()),
            Line::QUANTITY.set(1),
            Line::UNIT_PRICE_MINOR.set(1),
        ])
        .await;
    assert!(matches!(cross, Err(Error::Constraint)));
    tx.rollback().await?;

    // Reusing a delivered event's unique identity fails after the audit
    // insert. Even if a caller catches that error, it cannot commit the
    // attempted stock change or replace the original attachment.
    let image = app.stage_image(&png(100)).await?;
    let mut cmd = app.command(f.buyer).await?;
    cmd.membership(f.org, Membership::USER, Membership::ACTIVE)
        .await?;
    cmd.update(
        &QuerySet::new(Filter::all()),
        f.notebook,
        None,
        vec![Product::STOCK.set(0)],
    )
    .await?;
    cmd.attach(id, image).await?;
    assert!(matches!(
        cmd.record(id, "shop.order_placed", &["stock"], 1, true)
            .await,
        Err(Error::Duplicate)
    ));
    assert!(cmd.commit().await.is_err());
    assert_eq!(f.stock(app, f.notebook).await?, 5);
    assert_eq!(app.audit("shop.Purchase", id.get()).await?.len(), 1);

    let mut tx = f.tx(app).await?;
    tx.update(
        &QuerySet::new(Filter::all()),
        f.notebook,
        None,
        vec![
            Product::NAME.set("New notebook".into()),
            Product::PRICE_MINOR.set(1100),
        ],
    )
    .await?;
    tx.commit().await?;
    let saved = Saved {
        path: with_image,
        data: normalized,
        photo,
        receipt,
        id,
    };
    saved.replay(app, f, buyer).await?;
    assert_eq!(
        buyer.get(&detail).await?.expect_status(200).json()?,
        saved.receipt
    );
    failures(app, f, buyer, &path, foreign).await?;
    super::membership::other_organization(app, f, buyer, annex, foreign).await?;
    check_membership(app, f, buyer, &saved, &detail, annex).await?;
    Ok(saved)
}

async fn failures(
    app: &Application,
    f: &Fixture,
    buyer: &mut Client,
    path: &str,
    foreign: Key<Product>,
) -> Result<()> {
    let mut tx = f.tx(app).await?;
    let sold = tx.insert::<Product>(product("SOLD", 0, 1, "KRW")).await?;
    let usd = tx.insert::<Product>(product("USD", 3, 10, "USD")).await?;
    let big = tx
        .insert::<Product>(product("LIMIT", 2, i64::MAX, "KRW"))
        .await?;
    tx.commit().await?;
    // The first product would qualify on its own. A failing second product
    // must leave both the inventory and all order records unchanged.
    for (id, quantity, status, code) in [
        (sold.id, "1", 409, "insufficient_stock"),
        (usd.id, "1", 409, "currency_mismatch"),
        (big.id, "1", 409, "amount_overflow"),
        (big.id, "2", 409, "amount_overflow"),
        (foreign, "1", 404, "not_found"),
    ] {
        let data = json!({"idempotency_key":"retry-after-rejection","lines":[
            {"product_id":f.notebook,"quantity":"1"}, {"product_id":id,"quantity":quantity}
        ]});
        let response = buyer
            .post_json(path, data)
            .await?
            .expect_status(status)
            .json()?;
        assert_eq!(response["code"], code);
        assert_eq!(f.stock(app, f.notebook).await?, 5);
        assert_eq!(f.counts(app).await?, (1, 2));
    }
    assert!(!app.jobs().ok_or(Error::Internal)?.deliver_one().await?);
    Ok(())
}

async fn check_membership(
    app: &Application,
    f: &Fixture,
    buyer: &mut Client,
    saved: &Saved,
    detail: &str,
    annex: Key<Organization>,
) -> Result<()> {
    let members = QuerySet::new(Membership::USER.belongs_to(f.buyer));
    let mut tx = f.tx(app).await?;
    let member = tx.one(&members).await?;
    tx.update(
        &members,
        member.id,
        None,
        vec![Membership::CAN_ORDER.set(false)],
    )
    .await?;
    tx.commit().await?;
    // A retry still requires current ordering permission. Invalid bytes
    // must not reach the image decoder before that authorization.
    upload(buyer, &saved.path, &saved.data, b"<svg/>")
        .await?
        .expect_status(403);
    upload(buyer, &saved.path, &saved.data, &saved.photo)
        .await?
        .expect_status(403);
    buyer.get(detail).await?.expect_status(200);
    let requests = format!("/api/organizations/{}/order-requests/", f.org);
    buyer
        .post_json(&requests, saved.data.clone())
        .await?
        .expect_status(403);
    super::membership::revoke_while_order_waits(app, f, member.id).await?;
    for path in [
        detail.to_owned(),
        format!("{requests}{}/", saved.id),
        format!("{detail}image/"),
        format!("{detail}thumb/"),
        format!("/api/organizations/{}/products/", f.org),
        format!("/api/organizations/{}/orders/", f.org),
    ] {
        buyer.get(&path).await?.expect_status(404);
    }
    upload(buyer, &saved.path, &saved.data, &saved.photo)
        .await?
        .expect_status(404);
    let spending = format!("/api/organizations/{}/spending/", f.org);
    buyer.get(&spending).await?.expect_status(404);
    buyer
        .post_json(
            &format!("{spending}acknowledge/"),
            json!({"order_ids":[saved.id]}),
        )
        .await?
        .expect_status(404);
    super::membership::after_revocation(app, f, buyer, annex, saved.id).await?;
    let mut tx = f.tx(app).await?;
    tx.update(
        &members,
        member.id,
        None,
        vec![
            Membership::ACTIVE.set(true),
            Membership::CAN_ORDER.set(true),
        ],
    )
    .await?;
    tx.commit().await
}
