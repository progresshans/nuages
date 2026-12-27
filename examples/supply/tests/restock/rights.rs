//! Follow an already open inventory form while its operator's effective
//! permissions change. This runs inside the existing portable Supply fixture.
use super::{Application, Client, Result, json};

const RIGHTS: &str = "/admin/permissions/";
const LIST: &str = "/admin/inventory/edit-list/";
const TEAM: &str = "shelf_team";
const USER: &str = "shelf_editor";

async fn open_forms(client: &mut Client, product: &str) -> Result<()> {
    client
        .get(&format!("/admin/inventory/{product}/change/"))
        .await?
        .expect_status(200);
    let list = client.get(LIST).await?.expect_status(200);
    assert!(list.text()?.contains(&format!("row:{product}:on_hand")));
    // The displayed form belongs to this session. Do not fetch the next
    // session's token after a grant change has invalidated this one.
    client.csrf().await?;
    Ok(())
}

async fn rejected(client: &mut Client, product: &str, version: i64, code: &str) -> Result<()> {
    let edit = format!("/admin/inventory/{product}/change/");
    let selection = format!("{product}:{version}");
    let column = format!("row:{product}:on_hand");
    let (quantity, reference) = if version == 1 {
        ("8", "STOCK-88")
    } else {
        ("10", "STOCK-89")
    };
    client
        .post_form(
            &edit,
            &[
                ("version", &version.to_string()),
                ("name", "Storage box"),
                ("on_hand", quantity),
            ],
        )
        .await?
        .expect_status(403);
    client
        .post_form(LIST, &[("selected", &selection), (&column, quantity)])
        .await?
        .expect_status(403);
    let denied = client
        .patch_json(
            &format!("/api/inventory/{product}/"),
            json!({"version":version,"on_hand":quantity,"operation_ref":reference}),
        )
        .await?
        .expect_status(403)
        .json()?;
    assert_eq!(denied["code"], code);
    Ok(())
}

pub(super) async fn exercise(app: &Application, manager: &mut Client) -> Result<()> {
    let auth = app.auth()?;
    let editor = app.test_user(USER).await?;
    auth.provision_staff(editor.id(), TEAM, "supply.Product.view")
        .await?;
    auth.set_permission(TEAM, "supply.Product.change", true)
        .await?;
    let delegate = app.test_user("rights_delegate").await?;
    auth.set_staff(delegate.id(), true).await?;
    auth.set_permission_manager(delegate.id(), true).await?;
    let mut console = delegate.login().await?;
    // Delegating the permission editor grants no product access.
    console.get("/admin/inventory/").await?.expect_status(403);
    console
        .post_form(
            RIGHTS,
            &[
                ("user", USER),
                ("model", "supply.Product"),
                ("previous", ""),
                ("view", "1"),
                ("change", "1"),
            ],
        )
        .await?
        .expect_status(303);

    let selection = console
        .get(&format!("{RIGHTS}?user={USER}"))
        .await?
        .expect_status(200);
    assert!(
        selection
            .text()?
            .contains(r#"name="previous" value="view,change""#)
    );
    assert!(selection.text()?.contains("그룹에서 허용"));

    let initial = manager
        .post_json(
            "/api/inventory/",
            json!({"name":"Storage box","sku":"BOX-88","on_hand":"3","reorder_at":"6"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id = initial["id"].as_str().unwrap();
    let api = format!("/api/inventory/{id}/");
    let history = format!("/admin/inventory/{id}/history/");
    let movements = format!("{api}movements/");
    let mut first = editor.login().await?;
    open_forms(&mut first, id).await?;

    // Direct grants are removed, but group change is still effective after
    // signing in again. The old submission must fail even in this case.
    let revoke = console
        .post_form(
            RIGHTS,
            &[
                ("user", USER),
                ("model", "supply.Product"),
                ("previous", "view,change"),
            ],
        )
        .await?
        .expect_status(303);
    let grants = app.audit("@staff/permissions", editor.id()).await?;
    assert_eq!(grants.len(), 2);
    assert_eq!(grants[1].actor_id, delegate.public_id().to_string());
    assert_eq!(
        grants[1].fields,
        ["supply.Product.view", "supply.Product.change"]
    );
    assert_eq!(
        revoke.header("x-request-id"),
        Some(grants[1].request_id.as_str())
    );
    rejected(&mut first, id, 1, "csrf_failed").await?;
    assert_eq!(manager.get(&api).await?.json()?, initial);
    assert_eq!(manager.get(&movements).await?.json()?["items"], json!([]));
    let mut inherited = editor.login().await?;
    let saved = inherited
        .patch_json(
            &api,
            json!({"version":1,"on_hand":"8","operation_ref":"STOCK-88"}),
        )
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(saved["version"], 2);
    let ledger = manager.get(&movements).await?.expect_status(200).json()?;
    assert_eq!(ledger["items"].as_array().unwrap().len(), 1);

    // Revoke the remaining source. The displayed revision still matches,
    // so a failure here cannot be attributed to a stale stock value.
    open_forms(&mut inherited, id).await?;
    auth.set_permission(TEAM, "supply.Product.change", false)
        .await?;
    rejected(&mut inherited, id, 2, "csrf_failed").await?;
    let mut reader = editor.login().await?;
    rejected(&mut reader, id, 2, "forbidden").await?;
    assert_eq!(reader.get(&api).await?.expect_status(200).json()?, saved);
    assert_eq!(
        reader.get(&movements).await?.expect_status(200).json()?,
        ledger
    );
    let changes = app.audit("inventory.items", id.parse().unwrap()).await?;
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[1].actor_id, editor.public_id().to_string());
    assert_eq!(changes[1].fields, ["on_hand"]);
    let log = reader.get(&history).await?.expect_status(200);
    assert!(log.text()?.contains(&changes[1].request_id));

    // History follows the current view grant, even for the actual author.
    auth.set_permission(TEAM, "supply.Product.view", false)
        .await?;
    reader.get(&history).await?.expect_status(401);
    let mut former = editor.login().await?;
    former.get(&history).await?.expect_status(403);
    former.get(&api).await?.expect_status(404);
    former
        .get(&format!("/api/catalog/{id}/"))
        .await?
        .expect_status(200);
    approved_purchase(app, manager, id).await
}

// The manager keeps the account permission throughout. Only the row's
// state changes, closing editing through both the admin and JSON API.
async fn approved_purchase(app: &Application, manager: &mut Client, product: &str) -> Result<()> {
    let order = manager
        .post_json(
            "/api/purchases/",
            json!({"product_id":product,"supplier":"Storage","quantity":"4"}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id = order["id"].as_str().unwrap();
    let edit = format!("/admin/purchases/{id}/change/");
    let api = format!("/api/purchases/{id}/");
    manager.get(&edit).await?.expect_status(200);
    let approved = manager
        .post_json(&format!("{api}approve/"), json!({"version":1}))
        .await?
        .expect_status(200)
        .json()?;
    manager
        .post_form(
            &edit,
            &[("version", "1"), ("supplier", "Storage"), ("quantity", "7")],
        )
        .await?
        .expect_status(403);
    manager
        .patch_json(&api, json!({"version":approved["version"],"quantity":"7"}))
        .await?
        .expect_status(403);
    assert_eq!(
        manager.get(&api).await?.expect_status(200).json()?,
        approved
    );
    let decisions = app.audit("purchasing.items", id.parse().unwrap()).await?;
    assert_eq!(decisions.len(), 2);
    assert_eq!(decisions[1].action, "supply.approve");
    Ok(())
}
