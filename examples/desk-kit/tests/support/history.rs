//! Each test starts with a different empty database. The host supplies its
//! own entry points and loads exactly the same modules as the real server.
#[path = "../../../../crates/nuages/tests/support/isolated.rs"]
mod isolated;

use super::{desk_app, without_desk};
use desk_kit::{ACKNOWLEDGMENTS, NOTICES, Notice};
use nuages::{Application, Client, prelude::*};
use serde_json::{Value, json};
use std::fs;

const READER: &str = "notice_operator";
const LIST: &str = "/api/notices/";
const ACK: &str = "/api/notices/1/acknowledge/";

#[tokio::test]
#[ignore = "run ./db verify sqlite pg mysql --desk"]
async fn upgrade() -> Result<()> {
    exercise(false).await
}

#[tokio::test]
#[ignore = "run ./db verify sqlite pg mysql --desk"]
async fn compact() -> Result<()> {
    exercise(true).await
}

async fn login(app: &Application, password: &str) -> Result<Client> {
    let mut client = app.client();
    client
        .post_json(
            "/api/auth/login/",
            json!({"username":READER, "password":password}),
        )
        .await?
        .expect_status(200);
    Ok(client)
}

async fn seed(app: &Application, password: &str) -> Result<(Value, Value)> {
    let auth = app.auth()?;
    let user = auth.create_user(READER, password).await?;
    auth.set_staff(user.id, true).await?;
    auth.set_model_permissions::<Notice>(user.id, &Permission::ALL)
        .await?;
    let mut client = login(app, password).await?;
    let draft = client
        .post_json(LIST, json!({"title":"교대", "body":"Keep this notice"}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(draft["id"], "1");
    let published = client
        .patch_json("/api/notices/1/", json!({"version":1,"published":true}))
        .await?
        .expect_status(200)
        .json()?;
    assert_eq!(published["version"], 2);
    let history = app.audit(NOTICES, 1).await?;
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|e| e.actor_id == user.id.to_string()));
    Ok((published, serde_json::to_value(history)?))
}

async fn exercise(compact: bool) -> Result<()> {
    let url = isolated::database_url()?;
    let root = tempfile::tempdir()?;
    let original = desk_kit::notices(without_desk())
        .database_url(&url)
        .project(root.path())?;
    let base = original.migrations().make()?.unwrap();
    let original_bytes = fs::read(&base)?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let legacy = if compact {
        None
    } else {
        original.migration_command("apply").await?;
        let app = original.start().await?;
        let fixture = seed(&app, &password).await?;
        app.close().await;
        Some(fixture)
    };

    let current = desk_app().database_url(&url).project(root.path())?;
    let files = current.migrations();
    let change = files.preview()?.unwrap();
    assert!(matches!(&change.changes[..],
        [MigrationChange::CreateTable { model, .. }] if model == ACKNOWLEDGMENTS));
    let latest = files.make()?.unwrap();
    let latest_bytes = fs::read(&latest)?;
    let preview = files.preview_squash(change.id)?;
    let manifest = files.squash(change.id)?;
    assert_eq!(fs::read_to_string(&manifest)?, preview);
    files.check_history()?;

    // A direct declaration must produce the very same stored schema.
    let fresh = tempfile::tempdir()?;
    let direct = desk_app().project(fresh.path())?;
    let new_file = direct.migrations().make()?.unwrap();
    let declared: Value = serde_json::from_slice(&fs::read(new_file)?)?;
    let upgraded: Value = serde_json::from_slice(&latest_bytes)?;
    assert_eq!(declared["after"], upgraded["after"]);

    if compact {
        current.migration_squashed("plan").await?;
        current.migration_squashed("apply").await?;
    } else {
        assert!(current.migration_squashed("apply").await.is_err());
        current.migration_command("apply").await?;
    }
    let app = current.start().await?;
    let (notice, audit) = match legacy {
        Some(previous) => previous,
        None => seed(&app, &password).await?,
    };
    let mut operator = login(&app, &password).await?;
    assert_eq!(
        operator
            .get("/api/notices/1/")
            .await?
            .expect_status(200)
            .json()?,
        notice
    );
    operator
        .post_json(ACK, json!({"version":1}))
        .await?
        .expect_status(409);
    let receipt = operator
        .post_json(ACK, json!({"version":2}))
        .await?
        .expect_status(201)
        .json()?;
    assert_eq!(receipt["notice_id"], notice["id"]);
    assert_eq!(receipt["version"], notice["version"]);

    // The db helper also inspects the surviving FK directly after this test.
    let other = operator
        .post_json(
            LIST,
            json!({"title":"Cleanup","body":"Temporary","published":true}),
        )
        .await?
        .expect_status(201)
        .json()?;
    let id = other["id"].as_str().unwrap();
    assert_ne!(id, "1");
    operator
        .post_json(&format!("{LIST}{id}/acknowledge/"), json!({"version":1}))
        .await?
        .expect_status(201);
    operator
        .delete(&format!("{LIST}{id}/?version=1"))
        .await?
        .expect_status(204);
    app.close().await;

    current.migration_command("apply").await?;
    let reopened = current.start().await?;
    let mut operator = login(&reopened, &password).await?;
    assert_eq!(
        operator.get(LIST).await?.expect_status(200).json()?["items"],
        json!([notice])
    );
    assert_eq!(
        operator
            .post_json(ACK, json!({"version":2}))
            .await?
            .expect_status(200)
            .json()?,
        receipt
    );
    assert_eq!(
        serde_json::to_value(reopened.audit(NOTICES, 1).await?)?,
        audit
    );
    assert_eq!(reopened.audit(ACKNOWLEDGMENTS, 1).await?.len(), 1);
    reopened.close().await;
    assert_eq!(fs::read(base)?, original_bytes);
    assert_eq!(fs::read(latest)?, latest_bytes);
    assert_eq!(fs::read_to_string(manifest)?, preview);
    Ok(())
}
