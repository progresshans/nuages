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

fn run(url: Option<String>) -> Result<()> {
    let runtime = super::scenario_runtime()?;
    let root = tempfile::Builder::new().rand_bytes(20).tempdir()?;
    let engine = url
        .as_deref()
        .and_then(|s| s.split_once(':'))
        .map_or("sqlite", |(scheme, _)| scheme);
    let configured = |published, masks| {
        let app = App::new("Sessions").accounts(Accounts::username());
        let app = comparisons::register(app);
        let app = expr_update::register(app);
        let app = nested::register(app);
        let app = nested_reads::register(app, published);
        let app = listing::register(app, published, masks);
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
        let app = reports::resource::register(app, published);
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
    let definition = |published| configured(published, listing::Masks::Columns);
    let legacy = definition(false).0.project(root.path())?;
    let first = legacy.migrations().make()?.unwrap();
    let original = std::fs::read(&first)?;
    runtime.block_on(legacy.migration_command("apply"))?;
    let app = runtime.block_on(legacy.start())?;
    let prior = runtime.block_on(audit_scope::seed(&app))?;
    let directory = runtime.block_on(nested_reads::seed(&app))?;
    runtime.block_on(listing::seed(&app))?;
    runtime.block_on(reports::resource::seed(&app))?;
    runtime.block_on(app.close());
    let (app, snapshot_gate) = definition(true);
    let project = app.audit_scopes().project(root.path())?;
    assert!(project.migrations().make()?.is_some());
    assert_eq!(std::fs::read(first)?, original);
    runtime.block_on(project.migration_command("apply"))?;
    let app = runtime.block_on(project.start())?;
    runtime.block_on(comparisons::exercise(&app, root.path()))?;
    runtime.block_on(expr_update::exercise(&app, engine))?;
    runtime.block_on(nested::exercise(&app, root.path(), engine))?;
    runtime.block_on(relations::exercise(&app, root.path()))?;
    runtime.block_on(through::exercise(&app))?;
    runtime.block_on(unique::exercise(&app))?;
    let offers = runtime.block_on(listing::exercise(&app))?;
    runtime.block_on(nested_reads::exercise(&app, &directory))?;
    runtime.block_on(reports::exercise(&app, engine))?;
    runtime.block_on(reports::resource::exercise(&app))?;
    runtime.block_on(seek::exercise(&app, root.path()))?;
    runtime.block_on(deadlines::exercise(&app, root.path()))?;
    runtime.block_on(snapshot::exercise(
        &app,
        snapshot_gate,
        project.database_path().is_some(),
    ))?;
    runtime.block_on(audit_scope::exercise(&app, &prior))?;
    runtime.block_on(app.close());
    let reopened = runtime.block_on(project.start())?;
    runtime.block_on(audit_scope::verify(&reopened, &prior))?;
    #[cfg(feature = "html")]
    runtime.block_on(permissions::exercise(&reopened))?;
    let offices = runtime.block_on(organization_routes::exercise(&reopened))?;
    runtime.block_on(reopened.close());
    let api = configured(true, listing::Masks::Full)
        .0
        .audit_scopes()
        .api_only()
        .project(root.path())?;
    let api = runtime.block_on(api.start())?;
    runtime.block_on(listing::compare_full_mask(&api, offers))?;
    runtime.block_on(offices.reopen(&api))?;
    runtime.block_on(api.close());
    runtime.block_on(super::login::exercise(
        || definition(true).0.audit_scopes(),
        root.path(),
    ))?;
    runtime.block_on(super::tokens::exercise(
        || definition(true).0.audit_scopes(),
        root.path(),
    ))?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[test]
fn on_local_sqlite() -> Result<()> {
    run(None)
}

#[test]
#[ignore = "run ./db verify sqlite pg mysql --queries"]
fn on_isolated_database() -> Result<()> {
    run(Some(isolated::database_url()?))
}
