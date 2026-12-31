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

mod automatic;
mod bounds;
mod composite;
mod current;
#[cfg(feature = "html")]
#[path = "permissions.rs"]
mod permissions;
mod pg_collections;
mod physical;
mod unique;

// An unoptimized build can reserve space for every scenario's future
// for the lifetime of run(). Construct and poll only the current step in
// its own frame. Drop that frame before entering the next scenario.
struct Steps(tokio::runtime::Runtime);

impl Steps {
    #[inline(never)]
    fn run<F: Future>(&self, make: impl FnOnce() -> F) -> F::Output {
        self.0.block_on(make())
    }
}

fn run(url: Option<String>) -> Result<()> {
    let steps = Steps(super::scenario_runtime()?);
    let root = tempfile::Builder::new().rand_bytes(20).tempdir()?;
    let engine = url
        .as_deref()
        .and_then(|s| s.split_once(':'))
        .map_or("sqlite", |(scheme, _)| scheme);
    let with_slots = |published, masks, slots| {
        let app = App::new("Sessions").accounts(Accounts::username());
        let app = pg_collections::register(app, engine, published);
        let app = automatic::register(app);
        let app = physical::register(app);
        let app = bounds::register(app, published);
        let app = comparisons::register(app);
        let app = composite::register(app, slots);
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
        let app = unique::register(app).model::<current::Offer>();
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
    let configured = |published, masks| with_slots(published, masks, composite::Stage::Current);
    let definition = |published| configured(published, listing::Masks::Columns);
    let slot_project = |stage| {
        with_slots(false, listing::Masks::Columns, stage)
            .0
            .project(root.path())
    };
    let legacy = slot_project(composite::Stage::Original)?;
    let first = legacy.migrations().make()?.unwrap();
    let original = std::fs::read(&first)?;
    steps.run(|| legacy.migration_command("apply"))?;
    let app = steps.run(|| legacy.start())?;
    steps.run(|| bounds::seed(&app))?;
    steps.run(|| pg_collections::seed(&app, engine))?;
    steps.run(|| composite::seed(&app))?;
    let prior = steps.run(|| audit_scope::seed(&app))?;
    let directory = steps.run(|| nested_reads::seed(&app))?;
    steps.run(|| listing::seed(&app))?;
    steps.run(|| reports::resource::seed(&app))?;
    steps.run(|| app.close());
    // Reversible index changes and additive column changes have separate
    // histories. Build the index while the original shelf rows are live.
    let indexed = slot_project(composite::Stage::Indexed)?;
    let preview = indexed.migrations().preview()?.unwrap();
    assert!(
        matches!(preview.changes.as_slice(), [MigrationChange::AlterKey { model, columns, unique: false, add: true }]
        if model == "rack.Slot" && columns == &["units"])
    );
    indexed.migrations().make()?;
    steps.run(|| indexed.migration_command("apply"))?;
    let (app, snapshot_gate) = definition(true);
    let project = app.audit_scopes().project(root.path())?;
    assert!(project.migrations().make()?.is_some());
    assert_eq!(std::fs::read(first)?, original);
    steps.run(|| project.migration_command("apply"))?;
    steps.run(|| automatic::annotations(&project, engine))?;
    let app = steps.run(|| project.start())?;
    steps.run(|| bounds::exercise(&app))?;
    steps.run(|| pg_collections::exercise(&app, engine, url.as_deref()))?;
    steps.run(|| composite::exercise(&app))?;
    steps.run(|| comparisons::exercise(&app, root.path()))?;
    steps.run(|| expr_update::exercise(&app, engine))?;
    steps.run(|| nested::exercise(&app, root.path(), engine))?;
    steps.run(|| relations::exercise(&app, root.path()))?;
    steps.run(|| through::exercise(&app))?;
    steps.run(|| unique::exercise(&app))?;
    steps.run(|| automatic::exercise(&app))?;
    steps.run(|| physical::exercise(&app))?;
    steps.run(|| current::exercise(&app))?;
    let (offers, memos) = steps.run(|| listing::exercise(&app))?;
    steps.run(|| nested_reads::exercise(&app, &directory))?;
    steps.run(|| reports::exercise(&app, engine))?;
    steps.run(|| reports::resource::exercise(&app))?;
    steps.run(|| seek::exercise(&app, root.path()))?;
    steps.run(|| deadlines::exercise(&app, root.path()))?;
    steps.run(|| snapshot::exercise(&app, snapshot_gate, project.database_path().is_some()))?;
    steps.run(|| audit_scope::exercise(&app, &prior))?;
    steps.run(|| app.close());
    // Reuse the same rows and restart to compare the flag-based policy.
    let flagged = configured(true, listing::Masks::Flags)
        .0
        .audit_scopes()
        .project(root.path())?;
    let reopened = steps.run(|| flagged.start())?;
    steps.run(|| listing::compare_flags(&reopened, memos))?;
    steps.run(|| audit_scope::verify(&reopened, &prior))?;
    #[cfg(feature = "html")]
    steps.run(|| permissions::exercise(&reopened))?;
    let offices = steps.run(|| organization_routes::exercise(&reopened))?;
    steps.run(|| reopened.close());
    let api = configured(true, listing::Masks::Full)
        .0
        .audit_scopes()
        .api_only()
        .project(root.path())?;
    let api = steps.run(|| api.start())?;
    steps.run(|| listing::compare_full_mask(&api, offers))?;
    steps.run(|| offices.reopen(&api))?;
    steps.run(|| api.close());
    steps.run(|| super::login::exercise(|| definition(true).0.audit_scopes(), root.path()))?;
    steps.run(|| super::tokens::exercise(|| definition(true).0.audit_scopes(), root.path()))?;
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
