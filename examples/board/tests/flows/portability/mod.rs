//! Exercise the same public application against one disposable database.
//! Invoke this shared test binary through ./db test, never ./db url.
mod accounts;
mod board;
mod storage;

#[path = "../../../../../crates/nuages/tests/support/isolated.rs"]
mod isolated;
use nuages::{Application, Error, Project, Result};

async fn install(project: &Project) -> Result<Application> {
    assert!(project.migrations().make()?.is_some());
    project.migration_command("plan").await?;
    project.migration_command("apply").await?;
    assert!(project.migrations().make()?.is_none());
    project.start().await
}

#[tokio::test]
#[ignore = "run with ./db test and NUAGES_TEST_ENGINE"]
async fn upgrade_and_publish_across_restarts() -> Result<()> {
    let url = isolated::database_url()?;
    let root = tempfile::Builder::new().rand_bytes(32).tempdir()?;
    let board = || board_app::app().database_url(&url);
    let initial = storage::v1(board()).project(root.path())?;
    let app = install(&initial).await?;
    let keys = storage::seed(&app).await?;
    app.close().await;

    let upgraded = storage::v2(board()).project(root.path())?;
    let app = install(&upgraded).await?;
    let tag = storage::upgrade(&app, keys).await?;
    accounts::check(&app).await?;
    let password = root
        .path()
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or(Error::Internal)?;
    let published = board::publish(&app, password).await?;
    app.close().await;

    // Reapplying an installed history must preserve both the original row
    // and all work committed after its upgrade, including undelivered jobs.
    upgraded.migration_command("apply").await?;
    upgraded.migration_command("status").await?;
    let app = upgraded.start().await?;
    storage::reopen(&app, tag).await?;
    board::reopen(&app, published, password).await?;
    app.close().await;
    Ok(())
}
