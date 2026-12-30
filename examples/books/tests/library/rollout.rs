//! Two application releases share a disposable installation while a shelf
//! note is added. The old writer knows neither the column nor its value.
use super::{isolated, project};
use nuages::{
    data::{MigrationPoint, MigrationRisk, RolloutStage},
    prelude::*,
};

#[derive(Model)]
#[model(name = "library.Shelf", table = "library_shelf")]
struct Before {
    id: Key<Self>,
    title: String,
}

#[derive(Model)]
#[model(name = "library.Shelf", table = "library_shelf")]
struct During {
    id: Key<Self>,
    title: String,
    note: Option<String>,
}

#[derive(Model)]
#[model(name = "library.Shelf", table = "library_shelf")]
struct After {
    id: Key<Self>,
    title: String,
    note: Option<String>,
    #[column(default = false)]
    confirmed: bool,
}

async fn exercise(database: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let prev = project(App::new("Before").model::<Before>(), root.path(), database)?;
    prev.migrations().make()?.unwrap();
    prev.migration_command("apply").await?;
    let live = prev.start().await?;
    let mut tx = live.transaction().await?;
    let old = tx.insert(vec![Before::TITLE.set("Rust".into())]).await?;
    // Prepare the very same write before and after the migration.
    tx.update(
        &Before::query(),
        old.id,
        None,
        vec![Before::TITLE.set("Rust 1".into())],
    )
    .await?;
    tx.commit().await?;
    let expanded = project(App::new("During").model::<During>(), root.path(), database)?;
    expanded.migrations().make()?.unwrap();
    let plan = expanded.migrations().rollout_from(1)?;
    assert!(plan.allows_old_http);
    assert_eq!(plan.through, 2);
    assert_eq!(plan.steps[0].stage, RolloutStage::Expand);
    assert!(!expanded.migrations().rollout_from(0)?.allows_old_http);
    assert!(!expanded.migrations().rollout_from(2)?.allows_old_http);
    assert!(expanded.migrations().rollout_from(3).is_err());
    let assessed = expanded.rollout_impact(1)?;
    assert!(assessed.allows_old_http);
    assert_eq!(assessed.through_checksum, plan.through_checksum);
    let note = assessed.steps[0].impact.as_ref().unwrap();
    assert!(note.tables.contains("library_shelf"));
    assert!(note.rebuilt_tables.is_empty());
    assert!(!note.risks.contains(&MigrationRisk::ExistingRowUpdate));
    let tip = plan.through_checksum.unwrap();
    assert!(prev.start_during_expansion(1, &tip).await.is_err());
    expanded.migration_command("apply").await?;
    assert!(prev.start().await.is_err());
    assert!(
        prev.start_during_expansion(1, &"0".repeat(64))
            .await
            .is_err()
    );
    assert!(expanded.start_during_expansion(1, &tip).await.is_err());
    let new = expanded.start().await?;
    let mut tx = new.transaction().await?;
    let id = Key::<During>::new(old.id.get())?;
    assert_eq!(tx.get(&During::query(), id).await?.note, None);
    tx.update(
        &During::query(),
        id,
        None,
        vec![During::NOTE.set(Some("A-7".into()))],
    )
    .await?;
    tx.commit().await?;
    let mut tx = live.transaction().await?;
    let row = tx
        .update(
            &Before::query(),
            old.id,
            None,
            vec![Before::TITLE.set("Rust 2".into())],
        )
        .await?;
    assert_eq!(row.title, "Rust 2");
    tx.commit().await?;
    live.close().await;
    let restarted = prev.start_during_expansion(1, &tip).await?;
    let mut tx = restarted.transaction().await?;
    tx.insert(vec![Before::TITLE.set("Go".into())]).await?;
    tx.commit().await?;
    restarted.close().await;
    let mut tx = new.transaction().await?;
    let rows = tx.all(&During::query().order_by(|s| s.id.asc())).await?;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title, "Rust 2");
    assert_eq!(rows[0].note.as_deref(), Some("A-7"));
    assert!(rows[1].note.is_none());
    tx.commit().await?;
    new.close().await;
    let later = project(App::new("After").model::<After>(), root.path(), database)?;
    assert!(later.migrations().make().is_err());
    later
        .migrations()
        .make_with(&[Upgrade::fill_bool::<After>("confirmed", false)])?
        .unwrap();
    let changed = later.migrations().rollout_from(1)?;
    assert!(!changed.allows_old_http);
    assert_eq!(changed.steps[1].stage, RolloutStage::Coordinate);
    let impact = later.rollout_impact(2)?;
    let required = impact.steps[0].impact.as_ref().unwrap();
    assert!(!impact.allows_old_http);
    if impact.engine == Some("sqlite") {
        assert!(required.rebuilt_tables.contains("library_shelf"));
    } else {
        assert!(required.risks.contains(&MigrationRisk::ExistingRowUpdate));
    }
    later.migration_command("apply").await?;
    assert!(prev.start_during_expansion(1, &tip).await.is_err());
    assert!(
        prev.start_during_expansion(1, &changed.through_checksum.unwrap())
            .await
            .is_err()
    );
    later.check_database().await?;
    graph_expansion(root.path(), database).await
}

#[derive(Model)]
#[model(name = "staff.Counter", table = "staff_counter")]
struct Counter {
    id: Key<Self>,
    label: String,
}

#[derive(Model)]
#[model(name = "catalog.Bookcase", table = "catalog_bookcase")]
struct Bookcase {
    id: Key<Self>,
    code: String,
}

#[derive(Model)]
#[model(name = "catalog.Bookcase", table = "catalog_bookcase")]
struct Annotated {
    id: Key<Self>,
    code: String,
    location: Option<String>,
}

// The staffed library adds an independent catalog after the staff records
// are installed. A fresh installation would order the two apps differently.
async fn graph_expansion(root: &std::path::Path, database: Option<&str>) -> Result<()> {
    let library = || App::new("Library").model::<After>().model::<Counter>();
    let staff = project(library(), root, database)?;
    staff
        .migrations()
        .make_app(&AppMigration::new("staff", "desk"))?
        .unwrap();
    staff.migration_command("apply").await?;
    let old = project(library().model::<Bookcase>(), root, database)?;
    old.migrations()
        .make_app(&AppMigration::new("catalog", "cases"))?
        .unwrap();
    old.migration_command("apply").await?;
    let old_app = old.start().await?;
    let mut tx = old_app.transaction().await?;
    let row = tx.insert(vec![Bookcase::CODE.set("A1".to_owned())]).await?;
    tx.commit().await?;
    old_app.close().await;

    let new = project(library().model::<Annotated>(), root, database)?;
    new.migrations()
        .make_app(&AppMigration::new("catalog", "notes"))?
        .unwrap();
    let start = "staff.desk,catalog.cases".parse::<MigrationPoint>()?;
    let plan = new.rollout_impact(start.clone())?;
    assert_eq!(plan.from, 5);
    assert_eq!(plan.through, 6);
    assert!(plan.allows_old_http);
    assert_eq!(
        plan.steps[0].app_migration.as_ref().unwrap().to_string(),
        "catalog.notes"
    );
    assert!(
        plan.steps[0]
            .impact
            .as_ref()
            .unwrap()
            .tables
            .contains("catalog_bookcase")
    );
    let tip = plan.through_checksum.unwrap();
    let other_order = "catalog.cases,staff.desk".parse::<MigrationPoint>()?;
    assert_eq!(
        new.migrations()
            .rollout_from(other_order)?
            .through_checksum
            .unwrap(),
        tip
    );
    let incomplete = "catalog.cases".parse::<MigrationId>()?;
    assert!(
        !new.migrations()
            .rollout_from(incomplete.clone())?
            .allows_old_http
    );
    assert!(
        old.start_during_expansion(start.clone(), &tip)
            .await
            .is_err()
    );
    new.migration_app("apply", "catalog", "notes").await?;
    assert!(old.start_during_expansion(incomplete, &tip).await.is_err());
    let current = new.start().await?;
    let key = Key::<Annotated>::new(row.id.get())?;
    let mut tx = current.transaction().await?;
    tx.update(
        &Annotated::query(),
        key,
        None,
        vec![Annotated::LOCATION.set(Some("North".into()))],
    )
    .await?;
    tx.commit().await?;
    let previous = old.start_during_expansion(start, &tip).await?;
    let mut tx = previous.transaction().await?;
    tx.update(
        &Bookcase::query(),
        row.id,
        None,
        vec![Bookcase::CODE.set("A2".to_owned())],
    )
    .await?;
    tx.commit().await?;
    previous.close().await;
    let mut tx = current.transaction().await?;
    let row = tx.get(&Annotated::query(), key).await?;
    assert_eq!(row.code, "A2");
    assert_eq!(row.location.as_deref(), Some("North"));
    tx.commit().await?;
    current.close().await;
    new.check_database().await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn optional_shelf_note_allows_only_the_pinned_expansion() -> Result<()> {
    exercise(None).await
}

#[tokio::test]
#[ignore = "run once per disposable server database"]
async fn shelf_rollout_on_isolated_database() -> Result<()> {
    exercise(Some(&isolated::database_url()?)).await
}

#[cfg(feature = "sqlite")]
#[test]
fn command_selects_the_engine_only_for_impact_and_never_opens_the_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let file = root.path().join("untouched.sqlite3");
    let catalog = books_app::catalog().project(root.path())?;
    catalog.migrations().make()?.unwrap();
    let review = |url: &str, impact: bool| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_books"));
        command
            .current_dir(root.path())
            .env("BOOKS_MIGRATION_STAGE", "catalog")
            .env("DATABASE_URL", url)
            .args(["migrations", "rollout", "--from", "0"]);
        if impact {
            command.arg("--impact");
        }
        command.output()
    };
    let bad = "unknown://reader:private-url@unused.invalid/books";
    let plain = review(bad, false)?;
    assert!(plain.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&plain.stdout)?,
        serde_json::to_value(catalog.migrations().rollout_from(0)?)?
    );
    let invalid = review(bad, true)?;
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains("private-url"));
    let actual = review(&format!("sqlite://{}", file.display()), true)?;
    assert!(actual.status.success());
    let output: serde_json::Value = serde_json::from_slice(&actual.stdout)?;
    assert_eq!(output, serde_json::to_value(catalog.rollout_impact(0)?)?);
    assert!(!file.exists());
    Ok(())
}

#[cfg(feature = "mysql")]
#[test]
fn checking_the_target_rejects_unsupported_partial_indexes_even_in_the_prefix() -> Result<()> {
    let root = tempfile::tempdir()?;
    let app = books_app::with_holds()
        .database_url("mysql://planner@unused.invalid/books?ssl-mode=VERIFY_IDENTITY")
        .project(root.path())?;
    app.migrations().make()?.unwrap();
    assert!(app.migrations().rollout_from(1)?.steps.is_empty());
    let error = app.rollout_impact(1).unwrap_err();
    assert!(error.to_string().contains("unique_if"));
    Ok(())
}
