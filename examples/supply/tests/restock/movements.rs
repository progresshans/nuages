use super::{Client, Result, UuidKey, isolated, json, login};
use serde_json::Value;

const ITEM: &str = "/api/inventory/1/";
const HISTORY: &str = "/api/inventory/1/movements/";
const LIST: &str = "/admin/inventory/edit-list/";

async fn history(client: &mut Client) -> Result<Value> {
    client.get(HISTORY).await?.expect_status(200).json()
}

async fn changes(manager: &mut Client) -> Result<()> {
    for sku in ["A", "B"] {
        manager
            .post_json(
                "/api/inventory/",
                json!({"sku":sku,"name":"Book","on_hand":"5","reorder_at":"1"}),
            )
            .await?
            .expect_status(201);
    }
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

async fn exercise(database: Option<String>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut site = supply::app();
    if let Some(url) = database {
        site = site.database_url(&url);
    }
    let project = site.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let owner = app.auth()?.create_user("keeper", &password).await?;
    app.auth()?
        .provision_staff(owner.id, "keepers", "supply.manage")
        .await?;
    let mut manager = login(&app, "keeper", &password).await?;
    app.client().get(HISTORY).await?.expect_status(401);
    changes(&mut manager).await?;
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
