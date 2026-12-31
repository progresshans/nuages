#[path = "restock/desk.rs"]
mod desk;
#[path = "../../desk-kit/tests/support/history.rs"]
mod desk_history;
#[path = "../../../crates/nuages/tests/support/isolated.rs"]
mod isolated;
#[path = "restock/movements.rs"]
mod movements;
#[path = "../../desk-kit/tests/support/receipts.rs"]
mod receipts;
#[path = "restock/rename.rs"]
mod rename;
#[path = "restock/rights.rs"]
mod rights;

use nuages::{Application, Client, Result, UuidKey};
use serde_json::json;
use supply::{app as desk_app, without_desk};

const EXPORT: &str = "/admin/inventory/pages/low/?page=1";
const THRESHOLDS: &str = "/admin/inventory/pages/thresholds/?page=1";
const CSV: &str = "/admin/inventory/pages/low-csv/?page=1";
const SCAN: &str = "/api/stock-check/?id=2&id=1&id=999&id=2";
const QUEUE: &str = "/admin/purchases/?status=pending";
const SUPPLIERS: &str = "/admin/purchases/pages/suppliers/";
const DEMAND: &str = "/admin/inventory/pages/demand/";

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn warehouse_bins_keep_their_local_numbers_across_commands() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = supply::configured_app()?.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let plan = project.verified_constraints().await?;
    assert_eq!(
        plan.models["supply.Shelf"].primary_columns,
        ["warehouse", "bin"]
    );
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_supply"))
            .current_dir(root.path())
            .env_remove("DATABASE_URL")
            .env_remove("NUAGES_ORIGIN")
            .arg("app")
            .args(args)
            .output()
    };
    assert!(run(&["shelf.add", "West", "1", "Paper"])?.status.success());
    assert!(run(&["shelf.add", "East", "1", "Pens"])?.status.success());
    assert!(
        !run(&["shelf.add", "West", "1", "Duplicate"])?
            .status
            .success()
    );
    assert!(
        run(&["shelf.rename", "West", "1", "Notebooks"])?
            .status
            .success()
    );
    assert!(!run(&["shelf.rename", "West", "1", "   "])?.status.success());
    let west = run(&["shelf.get", "West", "1"])?;
    assert!(west.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&west.stdout).unwrap(),
        json!({"warehouse":"West","bin":1,"label":"Notebooks"})
    );
    assert!(run(&["shelf.remove", "West", "1"])?.status.success());
    assert!(!run(&["shelf.get", "West", "1"])?.status.success());
    assert!(run(&["shelf.get", "East", "1"])?.status.success());
    Ok(())
}

async fn login(app: &Application, user: &str, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":user,"password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn notice_counts(root: &std::path::Path, clerk: &mut Client) -> Result<()> {
    // The installed command must open the test project's private SQLite file.
    let summary = |username: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_supply"))
            .current_dir(root)
            .env_remove("DATABASE_URL")
            .env_remove("NUAGES_ORIGIN")
            .args(["app", "desk.summary", username])
            .output()
    };
    // The clerk has already added one draft. A new command must see a later
    // publication while the number of drafts stays the same.
    for (total, published) in [(1, 0), (2, 1)] {
        if published == 1 {
            clerk
                .post_json(
                    "/api/notices/",
                    json!({"title":"Arrived","body":"The new stock is here","published":true}),
                )
                .await?
                .expect_status(201);
        }
        let page = clerk
            .get("/admin/notices/pages/summary/?lang=en")
            .await?
            .expect_status(200);
        let text = page
            .text()?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for (label, count) in [
            ("All notices", total),
            ("Published", published),
            ("Drafts", 1),
        ] {
            assert!(
                text.contains(&format!("{label} <strong>{count}</strong>")),
                "{label}"
            );
        }
        let output = summary("stock_reader")?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            format!("total={total} published={published} drafts=1")
        );
    }
    // Managing the shop does not grant the independent notice permission.
    let denied = summary("buyer")?;
    assert!(!denied.status.success() && denied.stdout.is_empty());
    Ok(())
}

async fn inventory(client: &mut Client) -> Result<()> {
    client
        .post_json(
            "/api/inventory/",
            json!({"name":"Invalid","sku":"P-\n10","on_hand":"8","reorder_at":"2"}),
        )
        .await?
        .expect_status(422);
    // Equality with the reorder point counts as low stock.
    client
        .post_form(
            "/admin/inventory/add/",
            &[
                ("name", "Pencil"),
                ("sku", "　P-10  "),
                ("on_hand", "3"),
                ("reorder_at", "3"),
            ],
        )
        .await?
        .expect_status(303);
    client
        .post_json(
            "/api/inventory/",
            json!({"name":"Notebook","sku":" N-10 ","on_hand":"4","reorder_at":"3"}),
        )
        .await?
        .expect_status(201);
    let scan = client.get(SCAN).await?.expect_status(200).json()?;
    let notebook = json!({"id":"2","sku":"N-10","on_hand":"4"});
    let pencil = json!({"id":"1","sku":"P-10","on_hand":"3"});
    assert_eq!(scan, json!({"items": [notebook, pencil, null, notebook]}));
    for query in ["", "id=0", "id=01", "id=1&id=abc", "id=9223372036854775808"] {
        client
            .get(&format!("/api/stock-check/?{query}"))
            .await?
            .expect_status(400);
    }
    let screen = client.get("/staff/").await?.expect_status(200);
    let html = screen.text()?.replace("&#x2f;", "/");
    assert!(html.contains("Pencil") && !html.contains("Notebook"));
    assert!(html.contains(QUEUE) && html.contains(EXPORT) && html.contains(CSV));
    assert!(html.contains(THRESHOLDS) && html.contains("품절 <strong>0</strong>"));
    let groups = client.get(THRESHOLDS).await?.expect_status(200).json()?;
    assert_eq!(
        groups["items"],
        json!([{"reorder_at":"3", "products":"1", "on_hand":"3"}])
    );
    let csv = client.get(CSV).await?.expect_status(200);
    assert_eq!(csv.header("x-app-page"), Some("1"));
    assert_eq!(csv.header("content-type"), Some("text/csv; charset=utf-8"));
    assert_eq!(
        csv.header("content-disposition"),
        Some("attachment; filename=\"restock.csv\"")
    );
    let data = csv.text()?;
    assert!(data.contains("상품명") && data.contains("부족 수량"));
    assert!(data.contains("\"1\",\"P-10\",\"Pencil\",\"3\",\"3\",\"0\""));
    assert!(!data.contains("Notebook"));
    assert!(html.contains("/admin/inventory/1/change/"));
    let file = client.get(EXPORT).await?.expect_status(200);
    assert_eq!(
        file.header("content-disposition"),
        Some("attachment; filename=\"restock.json\"")
    );
    assert_eq!(
        file.json()?["items"],
        json!([
            {"id":"1","sku":"P-10","name":"Pencil","on_hand":"3","reorder_at":"3"}
        ])
    );
    Ok(())
}

async fn purchase(app: &Application, client: &mut Client) -> Result<()> {
    let card = json!({"id":"1","sku":"P-10","name":"Pencil"});
    let public = app
        .client()
        .get("/api/catalog/?q=Pen")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(public["items"], json!([card]));
    let mut visitor = app.client();
    let by_sku = visitor
        .get("/api/catalog/?q=P-10&sku=P-10")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(by_sku, public);
    let padded = visitor
        .get("/api/catalog/?sku=%20P-10%E3%80%80")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(padded, public);
    for key in ["on_hand=3", "threshold=3", "sort=-on_hand"] {
        visitor
            .get(&format!("/api/catalog/?{key}"))
            .await?
            .expect_status(400);
    }
    let catalog = visitor
        .get("/catalog/?q=P-10&sku=P-10&sort=-sku")
        .await?
        .expect_status(200);
    let html = catalog.text()?;
    assert!(html.contains("Pencil") && !html.contains("Notebook"));
    assert!(html.contains(r#"name="sku""#) && html.contains(r#"value="-sku" selected"#));
    let available = client
        .get("/api/inventory/?q=-10&on_hand=4&threshold=3&sort=-reorder_at")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(available["items"].as_array().unwrap().len(), 1);
    assert_eq!(available["items"][0]["sku"], "N-10");
    let desk = client
        .get("/admin/inventory/?q=P-10&threshold=3&sort=on_hand")
        .await?
        .expect_status(200);
    assert!(desk.text()?.contains("Pencil") && !desk.text()?.contains("Notebook"));
    for path in [
        "/admin/inventory/?sort=reorder_at",
        "/api/inventory/?sort=threshold",
    ] {
        client.get(path).await?.expect_status(400);
    }
    let v1 = visitor
        .get("/api/v1/catalog/?page=1")
        .await?
        .expect_status(200);
    assert_eq!(v1.header("api-version"), Some("v1"));
    assert_eq!(
        v1.json()?["items"],
        json!([
            {"id":"2", "name":"Notebook"}, {"id":"1","name":"Pencil"}
        ])
    );
    visitor
        .get("/api/v1/catalog/?q=Pen")
        .await?
        .expect_status(400);
    let v2 = visitor
        .get("/api/v2/catalog/?q=Pen")
        .await?
        .expect_status(200);
    assert_eq!(v2.header("api-version"), Some("v2"));
    assert_eq!(v2.json()?, public);
    visitor
        .get("/api/v2/catalog/?sort=name")
        .await?
        .expect_status(400);
    assert_eq!(client.get("/api/catalog/1/").await?.json()?, card);

    let form = client
        .get("/admin/purchases/add/")
        .await?
        .expect_status(200);
    let html = form.text()?;
    let goods = html.find("<legend>품목과 수량</legend>").unwrap();
    let product = html.find("name=\"product_id\"").unwrap();
    let quantity = html.find("name=\"quantity\"").unwrap();
    let partner = html.find("<legend>거래처</legend>").unwrap();
    let supplier = html.find("name=\"supplier\"").unwrap();
    assert!(goods < product && product < quantity && quantity < partner && partner < supplier);
    let invalid = client
        .post_form(
            "/admin/purchases/add/",
            &[
                ("product_id", "1"),
                ("supplier", "Paper Mill"),
                ("quantity", "0"),
            ],
        )
        .await?
        .expect_status(422);
    let html = invalid.text()?;
    assert!(html.contains("href=\"#field-quantity\""));
    assert!(html.contains("value=\"Paper Mill\""));
    // The nested product exposes a card on read. Its scalar write-only
    // key must not be repopulated, even though the supplier can be shown.
    let (_, control) = html.split_once(r#"name="product_id""#).unwrap();
    let (attrs, _) = control.split_once('>').unwrap();
    assert!(!attrs.contains(r#"value="1""#));
    let submitted = client
        .post_json(
            "/api/purchases/",
            json!({"product_id":"1","supplier":"Paper Mill","quantity":"12"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(submitted["product"], card);
    assert_eq!(submitted["requester"]["username"], "buyer");
    assert_eq!(submitted["status"], "pending");
    let edit = client
        .get("/admin/purchases/1/change/")
        .await?
        .expect_status(200);
    let html = edit.text()?;
    let change = html.find("<legend>발주 내용 수정</legend>").unwrap();
    let supplier = html.find("name=\"supplier\"").unwrap();
    let quantity = html.find("name=\"quantity\"").unwrap();
    assert!(change < supplier && supplier < quantity);
    assert!(!html.contains("<legend>품목과 수량</legend>"));
    assert!(!html.contains("name=\"product_id\""));
    // Warm the same staff URL before and after the approval action.
    let staff = client.get("/staff/").await?.expect_status(200);
    assert!(staff.text()?.contains("승인 대기 <strong>1</strong>"));
    let totals = client.get(SUPPLIERS).await?.expect_status(200).json()?;
    assert_eq!(totals["pending"], "1");
    assert_eq!(
        totals["suppliers"]["items"],
        json!([
            {"supplier":"Paper Mill", "orders":"1", "units":"12"}
        ])
    );
    assert!(
        client
            .get(QUEUE)
            .await?
            .expect_status(200)
            .text()?
            .contains("Paper Mill")
    );

    client
        .post_form("/admin/purchases/1/approve/", &[("version", "1")])
        .await?
        .expect_status(303);
    client
        .post_json("/api/purchases/1/reject/", json!({"version":2}))
        .await?
        .expect_status(403);
    let decision = client.get("/api/purchases/?q=Mill").await?.json()?;
    assert_eq!(decision["items"][0]["status"], "approved");
    let staff = client.get("/staff/").await?.expect_status(200);
    assert!(staff.text()?.contains("승인 대기 <strong>0</strong>"));
    let totals = client.get(SUPPLIERS).await?.expect_status(200).json()?;
    assert_eq!(totals["pending"], "0");
    assert_eq!(totals["suppliers"]["items"], json!([]));
    assert!(
        !client
            .get(QUEUE)
            .await?
            .expect_status(200)
            .text()?
            .contains("Paper Mill")
    );
    let audit = app.audit("purchasing.items", 1).await?;
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[1].action, "supply.approve");

    client
        .post_form(
            "/admin/purchases/add/",
            &[
                ("product_id", "1"),
                ("supplier", "Backup"),
                ("quantity", "10"),
            ],
        )
        .await?
        .expect_status(303);
    let rejected = client
        .post_json("/api/purchases/2/reject/", json!({"version":1}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(rejected["product"], card);
    assert_eq!(rejected["status"], "rejected");

    // Warm the same page once more before changing the stock itself.
    assert!(
        client
            .get("/staff/")
            .await?
            .expect_status(200)
            .text()?
            .contains("Pencil")
    );
    // Only a physical receipt changes the count on hand.
    assert_eq!(
        client.get(EXPORT).await?.json()?["items"][0]["on_hand"],
        "3"
    );
    client
        .patch_json("/api/inventory/1/", json!({"version":1,"on_hand":"15"}))
        .await?
        .expect_status(200);
    assert_eq!(client.get(EXPORT).await?.json()?["items"], json!([]));
    assert_eq!(
        client
            .get(CSV)
            .await?
            .expect_status(200)
            .text()?
            .lines()
            .count(),
        1
    );
    assert!(
        !client
            .get("/staff/")
            .await?
            .expect_status(200)
            .text()?
            .contains("Pencil")
    );
    Ok(())
}

async fn paged_stock_desk(staff: &mut Client) -> Result<()> {
    // One existing low-stock product plus a full page of new products.
    for n in 1..=20 {
        staff.post_json("/api/inventory/", json!({
            "name":format!("Refill {n}"),"sku":format!("R-{n}"),"on_hand":"0","reorder_at":"1"
        })).await?.expect_status(201);
    }
    let first = staff.get("/staff/").await?.expect_status(200);
    let html = first.text()?.replace("&#x2f;", "/");
    assert!(html.contains("<strong>21</strong>") && html.contains(r#"href="/staff/?page=2""#));
    assert!(!html.contains("Refill 20"));
    let second = staff.get("/staff/?page=2").await?.expect_status(200);
    let html = second.text()?.replace("&#x2f;", "/");
    assert!(html.contains("Refill 20") && !html.contains("Refill 19"));
    assert!(html.contains("품절 <strong>20</strong>") && html.contains(THRESHOLDS));
    assert!(html.contains(r#"href="/staff/?page=1""#) && !html.contains("/staff/?page=3"));
    let export = "/admin/inventory/pages/low/?page=2";
    let csv = "/admin/inventory/pages/low-csv/?page=2";
    assert!(html.contains(export) && html.contains(csv));
    let data = staff.get(export).await?.expect_status(200).json()?;
    assert_eq!(data["items"].as_array().unwrap().len(), 1);
    assert_eq!(data["items"][0]["sku"], "R-20");
    assert_eq!(data["page"], 2);
    assert_eq!(data["has_next"], false);
    let file = staff.get(csv).await?.expect_status(200);
    assert_eq!(file.header("x-app-page"), Some("2"));
    assert!(file.text()?.contains("R-20") && !file.text()?.contains("R-19"));
    // A shared report still builds the links for this request.
    let again = staff.get("/staff/?page=2").await?.expect_status(200);
    assert!(again.text()?.replace("&#x2f;", "/").contains(csv));
    // The newest product is on the second inventory page. Its pending
    // order must move it to the first position before slicing the ranking.
    let last = &data["items"][0]["id"];
    staff
        .post_json(
            "/api/purchases/",
            json!({
                "product_id":last, "supplier":"Warehouse", "quantity":"5"
            }),
        )
        .await?
        .expect_status(201);
    let ranked = staff.get(DEMAND).await?.expect_status(200);
    let html = ranked.text()?.replace("&#x2f;", "/");
    assert!(html.find("Refill 20").unwrap() < html.find("Pencil").unwrap());
    assert!(html.contains("data-count=\"0\""));
    assert!(html.contains(&format!(r#"href="{DEMAND}?page=2""#)));
    let tail = staff
        .get(&format!("{DEMAND}?page=2"))
        .await?
        .expect_status(200);
    assert!(tail.text()?.contains("Refill 19") && !tail.text()?.contains("Refill 20"));
    Ok(())
}

// Check the same published contract as the staff requests below. A missed
// scan or missing neighbor is a null value, never an omitted field.
fn report_contracts(spec: &serde_json::Value) {
    let response = |path: &str| {
        &spec["paths"][path]["get"]["responses"]["200"]["content"]["application/json"]["schema"]
    };
    let scan = response("/api/stock-check/");
    let query = spec["paths"]["/api/stock-check/"]["get"]["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "id")
        .unwrap();
    assert_eq!(query["in"], "query");
    assert_eq!(query["required"], true);
    assert_eq!(query["style"], "form");
    assert_eq!(query["explode"], true);
    assert_eq!(query["schema"]["minItems"], 1);
    let key = &query["schema"]["items"];
    assert_eq!(key["type"], "string");
    assert_eq!(key["pattern"], "^[1-9][0-9]*$");
    assert_eq!(key["maxLength"], 19);
    assert_eq!(scan["additionalProperties"], false);
    let item = &scan["properties"]["items"]["items"];
    assert_eq!(item["type"], json!(["object", "null"]));
    assert_eq!(item["additionalProperties"], false);
    let fields = &item["properties"];
    assert_eq!(fields.as_object().unwrap().len(), 3);
    assert_eq!(fields["id"]["pattern"], "^[1-9][0-9]*$");
    assert_eq!(fields["sku"]["type"], "string");
    assert_eq!(fields["on_hand"]["pattern"], "^[0-9]+$");

    let history = response("/api/inventory/{id}/movements/");
    let page = &history["properties"];
    assert_eq!(page["page"]["minimum"], 1);
    assert_eq!(page["on_hand"]["pattern"], "^(0|[1-9][0-9]*)$");
    let movement = &page["items"]["items"];
    let line = &movement["properties"];
    assert_eq!(line["recorded_at"]["format"], "date-time");
    for signed in [
        &line["delta"],
        &line["running_delta"],
        &line["average_delta"]["properties"]["sum"],
    ] {
        assert_eq!(signed["pattern"], "^(0|-?[1-9][0-9]*)$");
    }
    for key in ["previous_balance", "next_balance"] {
        assert_eq!(line[key]["type"], json!(["string", "null"]));
        assert!(
            movement["required"]
                .as_array()
                .unwrap()
                .contains(&json!(key))
        );
    }
}

#[tokio::test]
async fn catalog_restock_and_purchasing_follow_the_current_grant() -> Result<()> {
    let root = tempfile::tempdir()?;
    #[cfg(feature = "report-cache")]
    let site = supply::cached_app(nuages::Cache::memory("restock", 16)?);
    #[cfg(not(feature = "report-cache"))]
    let site = supply::app();
    let project = site.project(root.path())?;
    report_contracts(&project.describe());
    #[cfg(feature = "french")]
    assert!(
        project.translation_report("fr")?.iter().any(|entry| {
            entry.key == "help.desk.notices.published" && entry.locale == Some("fr")
        })
    );
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let buyer = app.auth()?.create_user("buyer", &password).await?;
    app.auth()?
        .provision_staff(buyer.id, "buyers", "supply.manage")
        .await?;
    let mut staff = login(&app, "buyer", &password).await?;
    app.client().get(SCAN).await?.expect_status(401);
    inventory(&mut staff).await?;
    purchase(&app, &mut staff).await?;

    // Equal names use the second registered order term, independent of
    // insertion order. Explicit visitor sorting starts from a fresh order.
    staff
        .post_json(
            "/api/inventory/",
            json!({
                "name":"Pencil", "sku":"P-02", "on_hand":"9", "reorder_at":"3"
            }),
        )
        .await?
        .expect_status(201);
    for (suffix, first) in [("", "P-02"), ("&sort=-sku", "P-10")] {
        let page = app
            .client()
            .get(&format!("/api/catalog/?q=Pen{suffix}"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(page["items"][0]["sku"], first);
    }

    // CSV uses the same projected data. Spreadsheet escaping is a local
    // presentation choice and never changes the value in the database.
    staff
        .post_json(
            "/api/inventory/",
            json!({"name":"=표시, \"test\"","sku":"+SALE","on_hand":"1","reorder_at":"1"}),
        )
        .await?
        .expect_status(201);
    let file = staff.get(CSV).await?.expect_status(200);
    assert!(
        file.text()?
            .contains("\"\t+SALE\",\"\t=표시, \"\"test\"\"\"")
    );
    assert_eq!(staff.get(EXPORT).await?.json()?["items"][0]["sku"], "+SALE");

    // A stock reader can inspect the current counts, never the order queue.
    let clerk = app
        .test_staff::<desk_kit::Notice>(
            "stock_reader",
            &[nuages::Permission::View, nuages::Permission::Add],
        )
        .await?;
    app.auth()?
        .provision_staff(clerk.id(), "stock", "supply.Product.view")
        .await?;
    let mut clerk = clerk.login().await?;
    let page = clerk.get("/staff/").await?.expect_status(200);
    let html = page.text()?.replace("&#x2f;", "/");
    assert!(
        html.contains("/admin/inventory/")
            && !html.contains("/change/")
            && !html.contains("/admin/purchases/")
    );
    clerk.get("/admin/purchases/").await?.expect_status(403);
    clerk.get(SUPPLIERS).await?.expect_status(403);
    clerk.get(CSV).await?.expect_status(200);
    clerk.get(THRESHOLDS).await?.expect_status(200);
    clerk.get(SCAN).await?.expect_status(200);
    clerk
        .patch_json("/api/inventory/1/", json!({"version":2,"on_hand":"18"}))
        .await?
        .expect_status(403);
    let screen = clerk.get("/admin/notices/add/").await?.expect_status(200);
    assert!(screen.text()?.contains(r#"data-desk-input="notice""#));
    let notice = clerk
        .post_json(
            "/api/notices/",
            json!({"title":"Briefing","body":"Plan the next delivery"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(notice["published"], false);
    assert_eq!(app.audit(desk_kit::NOTICES, 1).await?.len(), 1);
    notice_counts(root.path(), &mut clerk).await?;
    receipts::exercise(&app, &mut clerk, &mut staff).await?;
    #[cfg(feature = "french")]
    {
        let editor = clerk
            .get("/admin/notices/add/?lang=fr")
            .await?
            .expect_status(200);
        let html = editor.text()?;
        assert!(html.contains("Enregistrer") && html.contains("Titre de l’annonce"));
        assert!(html.contains("Les annonces publiées restent réservées au personnel autorisé."));
        assert!(!html.contains("게시한 공지도"));
        let summary = clerk
            .get("/admin/notices/pages/summary/?lang=fr")
            .await?
            .expect_status(200);
        assert!(summary.text()?.contains("Annonces du personnel"));
    }
    paged_stock_desk(&mut staff).await?;
    // The same account is still staff, but no longer manages this shop.
    app.auth()?
        .set_membership(buyer.id, "buyers", false)
        .await?;
    let mut former = login(&app, "buyer", &password).await?;
    for path in [
        "/staff/",
        "/admin/inventory/",
        QUEUE,
        SUPPLIERS,
        DEMAND,
        EXPORT,
        CSV,
        THRESHOLDS,
        SCAN,
    ] {
        former.get(path).await?.expect_status(403);
    }
    for path in ["/api/inventory/?q=Pen", "/api/purchases/?q=Mill"] {
        assert_eq!(
            former.get(path).await?.expect_status(200).json()?["items"],
            json!([])
        );
    }
    assert_eq!(
        former
            .get("/api/catalog/1/")
            .await?
            .expect_status(200)
            .json()?,
        json!({"id":"1","sku":"P-10","name":"Pencil"})
    );
    app.close().await;
    Ok(())
}

// An embedding host may have a cache of its own, e.g. for a different report.
// Compiling support for the optional Supply cache must not turn sharing on.
#[cfg(feature = "report-cache")]
#[tokio::test]
async fn an_unrelated_host_cache_does_not_enable_shared_stock_results() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = supply::app()
        .cache(nuages::Cache::memory("other-report", 16)?)
        .project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let user = app.test_user("manager").await?;
    app.auth()?
        .provision_staff(user.id(), "buyers", "supply.manage")
        .await?;
    let mut staff = user.login().await?;
    assert!(
        !staff
            .get("/staff/")
            .await?
            .expect_status(200)
            .text()?
            .contains("Pencil")
    );
    staff
        .post_json(
            "/api/inventory/",
            json!({
                "name":"Pencil","sku":"P-10","on_hand":"1","reorder_at":"2"
            }),
        )
        .await?
        .expect_status(201);
    assert!(
        staff
            .get("/staff/")
            .await?
            .expect_status(200)
            .text()?
            .contains("Pencil")
    );
    app.close().await;
    Ok(())
}
