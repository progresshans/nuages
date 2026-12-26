//! One installation for related public storage scenarios. Live databases
//! must be disposable targets provided by the repository's db tool.
use super::audit_scope;
use super::comparisons;
use super::deadlines;
use super::expr_update;
use super::isolated;
use super::listing;
use super::nested;
use super::nested_reads;
use super::organization_routes;
use super::relations;
use super::reports;
use super::seek;
use super::snapshot;
use super::through;
use nuages::prelude::*;

#[cfg(feature = "html")]
#[path = "permissions.rs"]
mod permissions;
mod unique;

async fn run(url: Option<String>) -> Result<()> {
    let root = tempfile::Builder::new().rand_bytes(20).tempdir()?;
    let engine = url
        .as_deref()
        .and_then(|s| s.split_once(':'))
        .map_or("sqlite", |(scheme, _)| scheme);
    let definition = |published| {
        let app = App::new("Sessions").accounts(Accounts::username());
        let app = comparisons::register(app);
        let app = expr_update::register(app);
        let app = nested::register(app);
        let app = nested_reads::register(app, published);
        let app = listing::register(app, published);
        let app = if published {
            organization_routes::register(app)
        } else {
            app
        };
        #[cfg(feature = "html")]
        let app = if published {
            permissions::register(app)
        } else {
            app
        };
        let app = relations::register(app);
        let app = through::register(app);
        let app = unique::register(app);
        let app = reports::register(app);
        let app = seek::register(app);
        let app = deadlines::register(app);
        let app = audit_scope::register(app);
        let (app, snapshot_gate) = snapshot::register(app);
        let app = if let Some(url) = url.as_deref() {
            app.database_url(url)
        } else {
            app
        };
        (app, snapshot_gate)
    };
    let legacy = definition(false).0.project(root.path())?;
    let first = legacy.migrations().make()?.unwrap();
    let original = std::fs::read(&first)?;
    legacy.migration_command("apply").await?;
    let app = legacy.start().await?;
    let prior = audit_scope::seed(&app).await?;
    let directory = nested_reads::seed(&app).await?;
    listing::seed(&app).await?;
    app.close().await;
    let (app, snapshot_gate) = definition(true);
    let project = app.audit_scopes().project(root.path())?;
    assert!(project.migrations().make()?.is_some());
    assert_eq!(std::fs::read(first)?, original);
    project.migration_command("apply").await?;
    let app = project.start().await?;
    comparisons::exercise(&app, root.path()).await?;
    expr_update::exercise(&app, engine).await?;
    nested::exercise(&app, root.path(), engine).await?;
    relations::exercise(&app, root.path()).await?;
    through::exercise(&app).await?;
    unique::exercise(&app).await?;
    listing::exercise(&app).await?;
    nested_reads::exercise(&app, &directory).await?;
    reports::exercise(&app, engine).await?;
    seek::exercise(&app, root.path()).await?;
    deadlines::exercise(&app, root.path()).await?;
    snapshot::exercise(&app, snapshot_gate, project.database_path().is_some()).await?;
    audit_scope::exercise(&app, &prior).await?;
    app.close().await;
    let reopened = project.start().await?;
    audit_scope::verify(&reopened, &prior).await?;
    #[cfg(feature = "html")]
    permissions::exercise(&reopened).await?;
    let offices = organization_routes::exercise(&reopened).await?;
    reopened.close().await;
    let api = definition(true)
        .0
        .audit_scopes()
        .api_only()
        .project(root.path())?
        .start()
        .await?;
    offices.reopen(&api).await?;
    api.close().await;
    super::login::exercise(|| definition(true).0.audit_scopes(), root.path()).await?;
    super::tokens::exercise(|| definition(true).0.audit_scopes(), root.path()).await?;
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
