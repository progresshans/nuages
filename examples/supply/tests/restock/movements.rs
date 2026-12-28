use super::{Client, Result, UuidKey, isolated, json, login};
use nuages::data::{AppMigration, MigrationId};
use serde_json::Value;

const ITEM: &str = "/api/inventory/1/";
const HISTORY: &str = "/api/inventory/1/movements/";
const LIST: &str = "/admin/inventory/edit-list/";

async fn history(client: &mut Client) -> Result<Value> {
    client.get(HISTORY).await?.expect_status(200).json()
}

async fn changes(app: &nuages::Application, manager: &mut Client) -> Result<()> {
    for sku in ["A", "B"] {
        let created = manager
            .post_json(
                "/api/inventory/",
                json!({"sku":format!("　{sku} "),"name":"Book","on_hand":"5","reorder_at":"1"}),
            )
            .await?
            .expect_status(201)
            .json()?;
        assert_eq!(created["sku"], sku);
    }
    let catalog = app
        .client()
        .get("/api/catalog/?sku=%20A%20")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(catalog["items"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["items"][0]["sku"], "A");
    assert_eq!(history(manager).await?["items"], json!([]));
    manager
        .patch_json(ITEM, json!({"version":1,"on_hand":"12"}))
        .await?
        .expect_status(200);
    manager
        .patch_json(ITEM, json!({"version":1,"on_hand":"18"}))
        .await?
        .expect_status(409);

    // The second version is stale. Neither the first row nor the movement
    // staged by its handler may survive the failed batch.
    manager
        .post_form(
            LIST,
            &[
                ("selected", "1:2"),
                ("row:1:on_hand", "9"),
                ("selected", "2:2"),
                ("row:2:on_hand", "10"),
            ],
        )
        .await?
        .expect_status(409);
    let result = history(manager).await?;
    assert_eq!(result["on_hand"], "12");
    assert_eq!(app.audit("inventory.items", 1).await?.len(), 2);
    assert_eq!(app.audit("inventory.items", 2).await?.len(), 1);
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    manager
        .post_form(
            LIST,
            &[
                ("selected", "1:2"),
                ("row:1:on_hand", "9"),
                ("selected", "2:1"),
                ("row:2:on_hand", "10"),
            ],
        )
        .await?
        .expect_status(303);
    manager
        .post_form(
            "/admin/inventory/1/change/",
            &[
                ("version", "3"),
                ("name", "Book"),
                ("on_hand", "11"),
                ("reorder_at", "1"),
            ],
        )
        .await?
        .expect_status(303);
    manager
        .patch_json(ITEM, json!({"version":4,"on_hand":"11","name":"Updated"}))
        .await?
        .expect_status(200);
    manager
        .patch_json(ITEM, json!({"version":5,"reorder_at":"2"}))
        .await?
        .expect_status(200);
    let early = history(manager).await?;
    let items = early["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0]["previous_balance"], Value::Null);
    assert_eq!(items[0]["delta"], "7");
    assert_eq!(items[1]["delta"], "-3");
    assert_eq!(items[1]["average_delta"], json!({"sum":"4","count":"2"}));
    assert_eq!(items[2]["running_delta"], "6");
    assert_eq!(items[2]["balance"], "11");
    for n in 0..18 {
        manager
            .patch_json(ITEM, json!({"version":n+6,"on_hand":(n+12).to_string()}))
            .await?
            .expect_status(200);
    }
    Ok(())
}

async fn pages(reader: &mut Client) -> Result<()> {
    let first = history(reader).await?;
    let last = reader
        .get(&format!("{HISTORY}?page=2"))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(first["has_next"], true);
    assert_eq!(last["has_next"], false);
    assert_eq!(last["on_hand"], "29");
    let head = first["items"].as_array().unwrap();
    let tail = last["items"].as_array().unwrap();
    assert_eq!((head.len(), tail.len()), (20, 1));
    let rows: Vec<_> = head.iter().chain(tail).collect();
    let mut seen = std::collections::HashSet::new();
    for (i, movement) in rows.iter().enumerate() {
        assert!(seen.insert(movement["id"].as_str().unwrap()));
        assert_eq!(movement["position"], (i + 1).to_string());
        if i > 0 {
            assert_eq!(movement["previous_balance"], rows[i - 1]["balance"]);
            assert_eq!(rows[i - 1]["next_balance"], movement["balance"]);
        }
    }
    assert_eq!(tail[0]["running_delta"], "24");
    assert_eq!(tail[0]["average_delta"], json!({"sum":"3","count":"3"}));
    assert_eq!(tail[0]["next_balance"], Value::Null);
    let other = reader
        .get("/api/inventory/2/movements/")
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(other["items"].as_array().unwrap().len(), 1);
    assert_eq!(other["items"][0]["running_delta"], "5");
    Ok(())
}

// Two independently authenticated operators count the same SKU. The
// business key protects a physical receipt after refreshing a stale page.
async fn concurrent_stock(
    app: &nuages::Application,
    keeper: &mut Client,
    keeper_id: i64,
    viewer: &mut Client,
) -> Result<()> {
    let operator = app.test_user("receiver").await?;
    app.auth()?
        .provision_staff(operator.id(), "warehouse", "supply.manage")
        .await?;
    let mut receiver = operator.login().await?;
    let item = keeper
        .post_json(
            "/api/inventory/",
            json!({"sku":"Count","name":"Pencil","on_hand":"10","reorder_at":"2"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id: i64 = item["id"].as_str().unwrap().parse().unwrap();
    let path = format!("/api/inventory/{id}/");
    let log = format!("{path}movements/");
    let edit = |version: i64, stock: &str, reference: &str| json!({"version":version,"on_hand":stock,"operation_ref":reference});
    viewer
        .patch_json(&path, edit(1, "13", "count-A"))
        .await?
        .expect_status(403);
    keeper
        .patch_json(&path, edit(1, "13", "   "))
        .await?
        .expect_status(422);
    keeper
        .patch_json(
            &path,
            json!({"version":1,"name":"ignored","operation_ref":"count-A"}),
        )
        .await?
        .expect_status(422);
    // A new no-op receipt fails after staging its claim. It must still be
    // possible to use count-A in the successful pair of edits below.
    keeper
        .patch_json(&path, edit(1, "10", "count-A"))
        .await?
        .expect_status(422);
    let (left, right) = tokio::join!(
        keeper.patch_json(&path, edit(1, "13", "  count-A  ")),
        receiver.patch_json(&path, edit(1, "8", "  count-B  ")),
    );
    let (left, right) = (left?, right?);
    let (winner, loser, actor, stock, used, retry) = if left.status() == 200 {
        (left, right, keeper_id, "13", "count-A", "count-B")
    } else {
        (right, left, operator.id(), "8", "count-B", "count-A")
    };
    let winner = winner.expect_status(200);
    assert_eq!(loser.expect_status(409).json()?["code"], "stale_version");
    let current = winner.json()?;
    assert_eq!(current["version"], 2);
    assert_eq!(current["on_hand"], stock);
    assert!(current.get("operation_ref").is_none());
    let audit = app.audit("inventory.items", id).await?;
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[1].actor_id, actor.to_string());
    assert_eq!(audit[1].version, Some(2));
    assert_eq!(audit[1].fields, ["on_hand"]);
    assert_eq!(
        winner.header("x-request-id"),
        Some(audit[1].request_id.as_str())
    );

    for amount in [stock, "99"] {
        let replay = keeper.patch_json(&path, edit(2, amount, used)).await?;
        assert_eq!(
            replay.expect_status(409).json()?["code"],
            "stock_operation_reused"
        );
    }
    assert_eq!(keeper.get(&path).await?.expect_status(200).json()?, current);
    let first = viewer.get(&log).await?.expect_status(200).json()?;
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["items"][0]["balance"], stock);
    assert_eq!(
        first["items"][0]["delta"],
        if stock == "13" { "3" } else { "-2" }
    );

    // Both clients resubmit the unconsumed reference with a fresh version.
    // Even simultaneous identical submissions must yield one movement.
    let (a, b) = tokio::join!(
        keeper.patch_json(&path, edit(2, "11", retry)),
        receiver.patch_json(&path, edit(2, "11", retry)),
    );
    let (a, b) = (a?, b?);
    let (a, b) = if a.status() == 200 { (a, b) } else { (b, a) };
    assert_eq!(a.expect_status(200).json()?["version"], 3);
    assert_eq!(b.expect_status(409).json()?["code"], "stale_version");
    let replay = receiver.patch_json(&path, edit(3, "12", retry)).await?;
    assert_eq!(
        replay.expect_status(409).json()?["code"],
        "stock_operation_reused"
    );
    let final_row = viewer.get(&path).await?.expect_status(200).json()?;
    assert_eq!(final_row["on_hand"], "11");
    assert_eq!(final_row["version"], 3);
    let result = viewer.get(&log).await?.expect_status(200).json()?;
    assert_eq!(result["items"].as_array().unwrap().len(), 2);
    assert_eq!(result["items"][1]["previous_balance"], stock);
    assert_eq!(result["items"][1]["balance"], "11");
    assert_eq!(result["items"][1]["running_delta"], "1");
    assert_eq!(app.audit("inventory.items", id).await?.len(), 3);

    // Another product may appear on the same receipt. Detailed admin forms
    // and JSON writes must agree on which references are already committed.
    keeper
        .post_form(
            "/admin/inventory/2/change/",
            &[
                ("version", "2"),
                ("name", "Book"),
                ("on_hand", "12"),
                ("reorder_at", "1"),
                ("operation_ref", used),
            ],
        )
        .await?
        .expect_status(303);
    let repeated = keeper
        .patch_json("/api/inventory/2/", edit(3, "14", used))
        .await?;
    assert_eq!(
        repeated.expect_status(409).json()?["code"],
        "stock_operation_reused"
    );
    Ok(())
}

async fn exercise(database: Option<String>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut site = supply::app();
    if let Some(url) = database {
        site = site.database_url(&url);
    }
    let project = site.project(root.path())?;
    let files = project.migrations();
    files.make_app(&AppMigration::new("nuages", "services"))?;
    files.make_app(&AppMigration::new("supply", "inventory"))?;
    // Desk Kit is authored from shared account storage on a separate
    // branch. The host can import its files before installing either app.
    let desk = tempfile::tempdir()?;
    let source = desk.path().join("migrations");
    files.branch_at(&source, "nuages.services".parse::<MigrationId>()?)?;
    let incoming = supply::app().project(desk.path())?;
    let notice = incoming
        .migrations()
        .make_app(&AppMigration::new("desk", "notices"))?
        .unwrap();
    let review = files.review_app_merge(&source)?;
    assert!(review.joins.is_empty());
    assert_eq!(review.incoming.len(), 1);
    assert_eq!(review.incoming[0].id.to_string(), "desk.notices");
    let imported = files.merge_apps_reviewed(&source, &review.fingerprint)?;
    assert_eq!(std::fs::read(&imported[0])?, std::fs::read(notice)?);
    let plan = project.migration_app("plan", "desk", "notices").await?;
    assert!(plan.contains("nuages.services") && !plan.contains("supply.inventory"));
    project
        .migration_app("apply", "supply", "inventory")
        .await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let owner = app.auth()?.create_user("keeper", &password).await?;
    app.auth()?
        .provision_staff(owner.id, "keepers", "supply.manage")
        .await?;
    let mut manager = login(&app, "keeper", &password).await?;
    app.client().get(HISTORY).await?.expect_status(401);
    changes(&app, &mut manager).await?;
    manager
        .get("/api/inventory/9999/movements/")
        .await?
        .expect_status(404);
    let reader = app.test_user("reader").await?;
    app.auth()?.set_staff(reader.id(), true).await?;
    app.auth()?
        .set_permission("viewers", "supply.Product.view", true)
        .await?;
    app.auth()?
        .set_membership(reader.id(), "viewers", true)
        .await?;
    let mut staff = reader.login().await?;
    pages(&mut staff).await?;
    concurrent_stock(&app, &mut manager, owner.id, &mut staff).await?;
    super::desk::exercise(&app, &mut manager, &mut staff).await?;
    super::rights::exercise(&app, &mut manager).await?;
    staff
        .patch_json(ITEM, json!({"version":24,"on_hand":"0"}))
        .await?
        .expect_status(403);
    app.auth()?
        .set_membership(reader.id(), "viewers", false)
        .await?;
    // A grant change revokes the old session. A fresh session still lacks
    // the inventory permission even though the account remains staff.
    staff.get(HISTORY).await?.expect_status(401);
    reader.login().await?.get(HISTORY).await?.expect_status(403);
    // Even an authorized deletion cannot orphan existing history.
    for action in ["view", "delete"] {
        app.auth()?
            .set_permission("keepers", &format!("supply.Product.{action}"), true)
            .await?;
    }
    let mut manager = login(&app, "keeper", &password).await?;
    manager
        .delete(&format!("{ITEM}?version=24"))
        .await?
        .expect_status(409);
    assert_eq!(app.audit("inventory.items", 1).await?.len(), 24);
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn supply_on_project_sqlite() -> Result<()> {
    exercise(None).await
}

#[tokio::test]
#[ignore = "run ./db verify sqlite pg mysql --supply"]
async fn supply_on_isolated_database() -> Result<()> {
    exercise(Some(isolated::database_url()?)).await
}
