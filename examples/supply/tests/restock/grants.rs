//! Upgrade the existing notice board before installing the receipt module.
//! The resource, storage and accounts stay put while the model name changes.
use crate::{isolated, login};
use desk_kit::{NOTICES, Notice};
use nuages::{Project, prelude::*};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[derive(Model)]
#[model(name = "desk.Bulletin", table = "desk_notice")]
#[schema(fields(id, title, body, published, version))]
struct Bulletin {
    id: Key<Self>,
    title: String,
    body: String,
    #[column(default = false)]
    published: bool,
    version: Revision,
}

impl Policy for Bulletin {
    const STAFF_PERMISSIONS: bool = true;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn model_grants_on_sqlite() -> Result<()> {
    exercise(None).await
}

#[tokio::test]
#[ignore = "use ./db test with a fresh isolated database"]
async fn model_grants_on_isolated_database() -> Result<()> {
    exercise(Some(&isolated::database_url()?)).await
}

async fn session(app: &Application, user: &str, password: &str) -> Result<String> {
    let auth = app.auth()?;
    let login = auth
        .login(&auth.session(None).await?, user, password)
        .await?;
    Ok(login.token().to_owned())
}

fn transfer(root: &Path, url: Option<&str>, apply: bool) -> Result<Value> {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_supply"));
    cli.current_dir(root)
        .env_remove("DATABASE_URL")
        .env_remove("NUAGES_ORIGIN")
        .args(["migrations", "rename-grants", Bulletin::NAME, Notice::NAME]);
    if let Some(url) = url {
        cli.env("DATABASE_URL", url);
    }
    if apply {
        cli.arg("--apply");
    }
    let output = cli.output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

async fn exercise(url: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = |app: App| -> Result<Project> {
        let app = match url {
            Some(url) => app.database_url(url),
            None => app,
        };
        app.project(root.path())
    };
    let old = project(
        supply::without_desk().commands().mount(
            Resource::<Bulletin>::new()
                .name(NOTICES)
                .api("/api/notices/"),
        ),
    )?;
    let first = old.migrations().make()?.unwrap();
    old.migration_command("apply").await?;
    let password = UuidKey::<()>::new_v4()?.to_string();
    let app = old.start().await?;
    let auth = app.auth()?;
    let writer = auth.create_user("writer", &password).await?;
    auth.set_staff(writer.id, true).await?;
    auth.set_model_permissions::<Bulletin>(writer.id, &Permission::ALL)
        .await?;
    let reader = auth.create_user("reader", &password).await?;
    auth.provision_staff(reader.id, "readers", "desk.Bulletin.view")
        .await?;
    auth.set_permission("readers", "desk.Bulletin.publish", true)
        .await?;
    auth.set_permission("readers", "desk.Bulletin.View", true)
        .await?;
    auth.set_membership(reader.id, "deputies", true).await?;
    auth.set_permission("deputies", "desk.Notice.change", true)
        .await?;
    let other = auth.create_user("manager", &password).await?;
    auth.provision_staff(other.id, "managers", "supply.manage")
        .await?;
    let other_session = session(&app, "manager", &password).await?;
    let writer_session = session(&app, "writer", &password).await?;
    let item = login(&app, "writer", &password)
        .await?
        .post_json("/api/notices/", json!({"title":"Shift","body":"Keep me"}))
        .await?
        .expect_status(201)
        .json()?;
    let audit = serde_json::to_value(app.audit(NOTICES, 1).await?)?;
    assert_eq!(audit.as_array().unwrap().len(), 1);
    app.close().await;

    let renamed = project(desk_kit::notices(supply::without_desk()))?;
    let second = renamed
        .migrations()
        .make_with(&[Upgrade::rename_model::<Notice>(Bulletin::NAME)])?
        .unwrap();
    let current = project(supply::configured_app()?)?;
    let third = current.migrations().make()?.unwrap();
    let files = [first, second, third];
    let contents = || {
        files
            .iter()
            .map(fs::read)
            .collect::<std::io::Result<Vec<_>>>()
    };
    let original = contents()?;
    assert!(
        current
            .rename_grants(Bulletin::NAME, Notice::NAME)
            .await
            .is_err()
    );
    current.migration_command("apply").await?;
    let status = current.migration_command("status").await?;
    // A new Change grant could combine with the reader's inherited View.
    let blocked = current
        .preview_grant_rename(Bulletin::NAME, Notice::NAME)
        .await?;
    assert!(blocked.conflict && !blocked.applied);
    assert_eq!(blocked.destination_grants, 1);
    assert!(
        current
            .rename_grants(Bulletin::NAME, Notice::NAME)
            .await
            .is_err()
    );
    let app = current.start().await?;
    let auth = app.auth()?;
    assert!(auth.existing_session(&writer_session).await?.is_some());
    let before = auth.find_user("writer").await?;
    assert!(before.can_model::<Bulletin>(Permission::View));
    assert!(!before.can_model::<Notice>(Permission::View));
    auth.set_permission("deputies", "desk.Notice.change", false)
        .await?;
    let reader_session = session(&app, "reader", &password).await?;
    app.close().await;

    let mut expected = json!({
        "migration":2, "from":"desk.Bulletin", "to":"desk.Notice",
        "direct_grants":4, "group_grants":1, "destination_grants":0,
        "conflict":false, "applied":false
    });
    assert_eq!(transfer(root.path(), url, false)?, expected);
    let app = current.start().await?;
    assert!(
        app.auth()?
            .existing_session(&reader_session)
            .await?
            .is_some()
    );
    assert!(
        app.auth()?
            .find_user("writer")
            .await?
            .can_model::<Bulletin>(Permission::Add)
    );
    app.close().await;
    expected["applied"] = json!(true);
    assert_eq!(transfer(root.path(), url, true)?, expected);
    assert_eq!(contents()?, original);
    assert_eq!(current.migration_command("status").await?, status);
    let app = current.start().await?;
    let auth = app.auth()?;
    assert!(auth.existing_session(&writer_session).await?.is_none());
    assert!(auth.existing_session(&reader_session).await?.is_none());
    assert!(auth.existing_session(&other_session).await?.is_some());
    let after = auth.find_user("writer").await?;
    assert_eq!(after.id, writer.id);
    for op in Permission::ALL {
        assert!(after.can_model::<Notice>(op));
        assert!(!after.can(&op.for_model::<Bulletin>()));
    }
    let inherited = auth.find_user("reader").await?;
    assert!(inherited.can_model::<Notice>(Permission::View));
    assert!(!inherited.can_model::<Notice>(Permission::Change));
    assert!(inherited.can("desk.Bulletin.publish") && inherited.can("desk.Bulletin.View"));
    assert!(!inherited.can("desk.Notice.publish"));
    assert_eq!(serde_json::to_value(app.audit(NOTICES, 1).await?)?, audit);
    let mut browser = login(&app, "reader", &password).await?;
    assert_eq!(
        browser
            .get("/api/notices/1/")
            .await?
            .expect_status(200)
            .json()?,
        item
    );
    let fresh = session(&app, "writer", &password).await?;
    app.close().await;
    let retry = current.rename_grants(Bulletin::NAME, Notice::NAME).await?;
    assert!(!retry.applied && !retry.conflict);
    assert_eq!(
        (
            retry.direct_grants,
            retry.group_grants,
            retry.destination_grants
        ),
        (0, 0, 5)
    );
    let app = current.start().await?;
    assert!(app.auth()?.existing_session(&fresh).await?.is_some());
    app.close().await;

    // A squash on a fresh database contains the final table, but never
    // executed the historical rename. It cannot justify a grant transfer.
    if url.is_none() {
        let fresh = tempfile::tempdir()?;
        current.migrations().squash(3)?;
        current
            .migrations()
            .branch_to(fresh.path().join("migrations"), None)?;
        let clean = supply::configured_app()?.project(fresh.path())?;
        clean.migration_squashed("apply").await?;
        assert!(
            clean
                .preview_grant_rename(Bulletin::NAME, Notice::NAME)
                .await
                .is_err()
        );
    }
    Ok(())
}
