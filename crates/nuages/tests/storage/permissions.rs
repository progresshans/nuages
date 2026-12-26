//! The same console used by a project operator, including real sessions.
use nuages::prelude::*;
use serde_json::json;

#[derive(Model)]
#[model(name = "desk.Topic", table = "desk_topic")]
#[schema(fields(id, name, version))]
struct Topic {
    id: Key<Self>,
    name: String,
    version: Revision,
}

impl Policy for Topic {
    const STAFF_PERMISSIONS: bool = true;
}

pub(super) fn register(app: App) -> App {
    app.admin_site("/staff-hub/").mount(
        Resource::<Topic>::new()
            .admin(Admin::at("/staff-hub/topics/").label("Topics"))
            .api("/api/topics/"),
    )
}

pub(super) async fn exercise(app: &Application) -> Result<()> {
    let admin = app.test_user("team_manager").await?;
    let colleague = app.test_user("assistant").await?;
    let auth = app.auth()?;
    assert!(
        auth.set_model_permissions::<Topic>(colleague.id(), &[Permission::View])
            .await
            .is_err()
    );
    auth.set_staff(admin.id(), true).await?;
    auth.set_staff(colleague.id(), true).await?;
    auth.set_permission_manager(admin.id(), true).await?;
    let mut manager = admin.login().await?;
    let mut reader = colleague.login().await?;
    let console = "/staff-hub/permissions/";
    let edit = "/staff-hub/permissions/?user=assistant";
    let grants = [
        ("user", "assistant"),
        ("model", "desk.Topic"),
        ("previous", ""),
        ("view", "1"),
        ("add", "1"),
    ];
    let home = manager.get("/staff-hub/").await?.expect_status(200);
    assert!(home.text()?.replace("&#x2f;", "/").contains(console));
    let page = manager.get(edit).await?.expect_status(200);
    assert!(page.text()?.contains("desk.Topic") && page.text()?.contains("name=\"delete\""));
    reader.get(console).await?.expect_status(403);
    reader.post_form(console, &grants).await?.expect_status(403);
    let mut invalid = grants;
    invalid[0] = ("user", "team_manager");
    manager
        .post_form(console, &invalid)
        .await?
        .expect_status(403);
    invalid = grants;
    invalid[1] = ("model", "nuages");
    manager
        .post_form(console, &invalid)
        .await?
        .expect_status(403);
    manager
        .post_form(
            console,
            &[
                ("user", "assistant"),
                ("model", "desk.Topic"),
                ("previous", ""),
                ("add", "1"),
            ],
        )
        .await?
        .expect_status(422);
    let saved = manager
        .post_form(console, &grants)
        .await?
        .expect_status(303);
    let redirect = saved.header("location").unwrap();
    assert!(
        manager
            .get(redirect)
            .await?
            .expect_status(200)
            .text()?
            .contains("권한을 저장했습니다")
    );
    assert!(
        !manager
            .get(edit)
            .await?
            .expect_status(200)
            .text()?
            .contains("권한을 저장했습니다")
    );
    manager
        .post_form(console, &grants)
        .await?
        .expect_status(409);
    reader.get("/staff-hub/topics/").await?.expect_status(401);
    let mut reader = colleague.login().await?;
    let detail = reader
        .post_json("/api/topics/", json!({"name":"Inventory"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(detail["name"], "Inventory");
    reader
        .post_form("/staff-hub/topics/1/delete/", &[("version", "1")])
        .await?
        .expect_status(403);
    let log = app.audit("@staff/permissions", colleague.id()).await?;
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].actor_id, admin.public_id().to_string());
    assert_eq!(log[0].fields, ["desk.Topic.view", "desk.Topic.add"]);
    auth.set_permission("visitors", &Permission::View.for_model::<Topic>(), true)
        .await?;
    auth.set_membership(colleague.id(), "visitors", true)
        .await?;
    manager
        .post_form(
            console,
            &[
                ("user", "assistant"),
                ("model", "desk.Topic"),
                ("previous", "view,add"),
            ],
        )
        .await?
        .expect_status(303);
    let page = manager.get(edit).await?.expect_status(200);
    assert!(page.text()?.contains("그룹에서 허용"));
    let mut reader = colleague.login().await?;
    reader.get("/staff-hub/topics/").await?.expect_status(200);
    reader
        .post_json("/api/topics/", json!({"name":"Not allowed"}))
        .await?
        .expect_status(403);
    let reserved = format!("@nuages/staff/{}", colleague.id());
    assert!(
        auth.set_membership(admin.id(), &reserved, true)
            .await
            .is_err()
    );
    assert!(auth.set_permission(&reserved, "test", true).await.is_err());
    // Re-applying empty direct grants does not invalidate a valid session.
    auth.set_model_permissions::<Topic>(colleague.id(), &[])
        .await?;
    reader.get("/staff-hub/topics/").await?.expect_status(200);
    auth.set_permission_manager(admin.id(), false).await?;
    manager.get(console).await?.expect_status(401);
    admin.login().await?.get(console).await?.expect_status(403);
    Ok(())
}
