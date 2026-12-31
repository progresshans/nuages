//! Use the same database, staff sessions and movement ledger as the portable
//! stock tests. An inventory editor can count stock without managing purchases.
use super::{Application, CSV, Client, DEMAND, QUEUE, Result, json};

#[path = "grants.rs"]
mod grants;

const PENDING: &str = "/admin/inventory/pages/pending/";
const BULK: &str = "/admin/purchases/approve-selected/";

async fn html(client: &mut Client, path: &str) -> Result<String> {
    Ok(client
        .get(path)
        .await?
        .expect_status(200)
        .text()?
        .replace("&#x2f;", "/"))
}

async fn visibility(manager: &mut Client, reader: &mut Client, id: &str) -> Result<()> {
    let page = html(
        manager,
        "/admin/inventory/?q=BIN-73&low=true&threshold=9&sort=on_hand",
    )
    .await?;
    assert!(page.contains("Sturdy tray") && page.contains("부족 수량") && page.contains(">7<"));
    assert!(page.contains("name=\"low\"") && page.contains(PENDING));
    assert!(page.contains(DEMAND));
    assert_eq!(
        manager
            .get(PENDING)
            .await?
            .expect_status(303)
            .header("location"),
        Some(QUEUE)
    );
    let partial = html(manager, "/admin/inventory/?q=BIN-").await?;
    assert!(!partial.contains("Sturdy tray"));
    let plentiful = html(manager, "/admin/inventory/?low=false&q=tray").await?;
    assert!(plentiful.contains("Large tray") && !plentiful.contains("Sturdy tray"));

    // Exact SKU search and a shortcut to pending orders are manager tools.
    // The underlying product counts remain visible to inventory readers.
    let page = html(reader, "/admin/inventory/?q=tray").await?;
    assert!(page.contains("Sturdy tray") && page.contains("Large tray"));
    assert!(!page.contains("name=\"low\"") && !page.contains(PENDING));
    assert!(!page.contains(DEMAND));
    assert!(
        !html(reader, "/admin/inventory/?q=BIN-73")
            .await?
            .contains("Sturdy tray")
    );
    for path in [
        PENDING,
        DEMAND,
        "/admin/inventory/?low=true",
        "/admin/inventory/?low=",
    ] {
        reader.get(path).await?.expect_status(403);
    }
    let detail = html(reader, &format!("/admin/inventory/{id}/")).await?;
    assert!(
        detail.contains("발주 기준 수량") && detail.contains("부족 수량") && detail.contains(">7<")
    );
    assert!(!detail.contains("/change/"));
    let csv = html(reader, CSV).await?;
    assert!(csv.contains("\"BIN-73\",\"Sturdy tray\",\"2\",\"9\",\"7\""));
    assert!(!csv.contains("Large tray"));
    assert!(html(reader, "/staff/").await?.contains("<dd>7</dd>"));
    for client in [reader, manager] {
        let catalog = client
            .get(&format!("/api/catalog/{id}/"))
            .await?
            .expect_status(200)
            .json()?;
        assert_eq!(
            catalog,
            json!({"id":id, "name":"Sturdy tray", "sku":"BIN-73"})
        );
    }
    Ok(())
}

// Bulk approval returns an outcome per purchase. The separate inventory
// edit-list test rolls back every selected row on a stale revision.
async fn approvals(
    app: &Application,
    manager: &mut Client,
    editor: &mut Client,
    product: &str,
) -> Result<()> {
    let mut ids = vec![];
    for vendor in ["East", "West"] {
        let row = manager
            .post_json(
                "/api/purchases/",
                json!({"product_id":product,"supplier":vendor,"quantity":"8"}),
            )
            .await?
            .expect_status(201)
            .json()?;
        ids.push(row["id"].as_str().unwrap().parse::<i64>().unwrap());
    }
    let first = ids[0];
    let second = ids[1];
    let demand = html(manager, DEMAND).await?;
    assert!(demand.contains(&format!(r#"data-product="{product}" data-count="2""#)));
    assert!(demand.find("Sturdy tray").unwrap() < demand.find("Large tray").unwrap());
    assert!(!demand.contains(">East<") && !demand.contains(">West<"));
    let stale = format!("/api/purchases/{second}/");
    manager
        .patch_json(&stale, json!({"version":1,"quantity":"12"}))
        .await?
        .expect_status(200);
    let a = format!("{first}:1");
    let b = format!("{second}:1");
    let selected = [("selected", a.as_str()), ("selected", b.as_str())];
    editor.post_form(BULK, &selected).await?.expect_status(403);
    assert!(html(manager, QUEUE).await?.contains(BULK));
    let response = manager.post_form(BULK, &selected).await?.expect_status(303);
    let receipt = html(manager, response.header("location").unwrap()).await?;
    for (id, code) in [(first, "completed"), (second, "stale_version")] {
        assert!(receipt.contains(&format!("data-id=\"{id}\" data-code=\"{code}\"")));
    }
    assert_eq!(
        app.audit("purchasing.items", first).await?[1].action,
        "supply.approve"
    );
    let log = app.audit("purchasing.items", second).await?;
    assert_eq!(log.len(), 2);
    assert_eq!(log[1].action, "edit");
    assert_eq!(manager.get(&stale).await?.json()?["status"], "pending");
    let demand = html(manager, DEMAND).await?;
    assert!(demand.contains(&format!(r#"data-product="{product}" data-count="1""#)));
    Ok(())
}

pub(super) async fn exercise(
    app: &Application,
    manager: &mut Client,
    reader: &mut Client,
) -> Result<()> {
    let worker = app.test_user("counter").await?;
    let auth = app.auth()?;
    auth.provision_staff(worker.id(), "counters", "supply.Product.view")
        .await?;
    for right in ["supply.Product.add", "supply.Product.change"] {
        auth.set_permission("counters", right, true).await?;
    }
    let mut editor = worker.login().await?;
    assert!(
        html(&mut editor, "/admin/inventory/add/")
            .await?
            .contains("name=\"reorder_at\"")
    );
    let product = editor
        .post_json(
            "/api/inventory/",
            json!({"sku":"BIN-73","name":"Sturdy tray","on_hand":"2","reorder_at":"9"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id = product["id"].as_str().unwrap();
    manager
        .post_json(
            "/api/inventory/",
            json!({"sku":"BIN-82","name":"Large tray","on_hand":"12","reorder_at":"9"}),
        )
        .await?
        .expect_status(201);
    visibility(manager, reader, id).await?;

    let api = format!("/api/inventory/{id}/");
    let edit = format!("/admin/inventory/{id}/change/");
    let form = html(&mut editor, &edit).await?;
    assert!(form.contains("name=\"on_hand\"") && !form.contains("name=\"reorder_at\""));
    assert!(form.contains("발주 기준 수량") && form.contains(">9<"));
    assert!(html(manager, &edit).await?.contains("name=\"reorder_at\""));
    editor
        .patch_json(&api, json!({"version":1,"on_hand":"4","reorder_at":"10"}))
        .await?
        .expect_status(403);
    let mut input = vec![
        ("version", "1"),
        ("on_hand", "4"),
        ("name", "Sturdy tray"),
        ("reorder_at", "10"),
    ];
    editor.post_form(&edit, &input).await?.expect_status(403);
    input.pop();
    input[1].1 = "-1";
    let invalid = editor.post_form(&edit, &input).await?.expect_status(422);
    let form = invalid.text()?;
    assert!(form.contains("발주 기준 수량") && form.contains(">9<"));
    assert!(!form.contains("name=\"reorder_at\""));
    input[1].1 = "4";
    manager
        .patch_json(&api, json!({"version":1,"reorder_at":"10"}))
        .await?
        .expect_status(200);
    editor.post_form(&edit, &input).await?.expect_status(409);
    input[0].1 = "2";
    let saved = editor.post_form(&edit, &input).await?.expect_status(303);
    approvals(app, manager, &mut editor, id).await?;
    let stock = reader
        .get(&format!("{api}movements/"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(stock["on_hand"], "4");
    assert_eq!(stock["items"].as_array().unwrap().len(), 1);
    assert_eq!(stock["items"][0]["delta"], "2");
    let log = app.audit("inventory.items", id.parse().unwrap()).await?;
    assert_eq!(log.len(), 3);
    assert_eq!(log[1].fields, ["reorder_at"]);
    let event = &log[2];
    assert_eq!(event.fields, ["on_hand"]);
    assert_eq!(event.actor_id, worker.public_id().to_string());
    assert_eq!(event.version, Some(3));
    assert!(event.created_at > 0);
    assert_eq!(
        saved.header("x-request-id"),
        Some(event.request_id.as_str())
    );
    let history = html(reader, &format!("/admin/inventory/{id}/history/")).await?;
    let latest = history
        .split_once("<li data-action=\"edit\">")
        .unwrap()
        .1
        .split_once("</li>")
        .unwrap()
        .0;
    assert!(
        latest.contains(&event.request_id) && latest.contains(&format!("#{}<", event.actor_id))
    );
    assert!(latest.contains("<time datetime=") && latest.contains(" UTC</time>"));
    assert!(latest.contains("data-field=\"on_hand\"") && !latest.contains("reorder_at"));
    assert!(!latest.contains("shortage") && !latest.contains("operation_ref"));
    Ok(())
}
