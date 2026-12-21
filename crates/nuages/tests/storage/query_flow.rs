//! One installation for related public storage scenarios. Live databases
//! must be disposable targets provided by the repository's db tool.
use super::comparisons;
use super::deadlines;
use super::expr_update;
use super::isolated;
use super::nested;
use super::relations;
use super::reports;
use super::seek;
use super::snapshot;
use nuages::prelude::*;

async fn run(url: Option<String>) -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(20).tempdir()?;
    let app = App::new("Sessions").accounts(Accounts::username());
    let app = comparisons::register(app);
    let app = expr_update::register(app);
    let app = nested::register(app);
    let app = relations::register(app);
    let app = reports::register(app);
    let app = seek::register(app);
    let app = deadlines::register(app);
    let (app, snapshot_gate) = snapshot::register(app);
    let engine = url
        .as_deref()
        .and_then(|s| s.split_once(':'))
        .map_or("sqlite", |(scheme, _)| scheme);
    let app = if let Some(url) = url.as_deref() {
        app.database_url(url)
    } else {
        app
    };
    let project = app.project(root.path())?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    comparisons::exercise(&app, root.path()).await?;
    expr_update::exercise(&app, root.path()).await?;
    nested::exercise(&app, root.path(), engine).await?;
    relations::exercise(&app, root.path()).await?;
    reports::exercise(&app, root.path()).await?;
    seek::exercise(&app, root.path()).await?;
    deadlines::exercise(&app, root.path()).await?;
    snapshot::exercise(&app, snapshot_gate, project.database_path().is_some()).await?;
    app.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn on_local_sqlite() -> Result<()> {
    run(None).await
}

#[tokio::test]
#[ignore = "run ./db verify sqlite pg mysql --queries"]
async fn on_isolated_database() -> Result<()> {
    run(Some(isolated::database_url()?)).await
}
