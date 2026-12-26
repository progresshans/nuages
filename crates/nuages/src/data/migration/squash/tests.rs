use crate::{
    App, Error, Project, Result,
    data::{
        DataMigration, Historical, HistoricalValue, Key, Migrations, Model, Upgrade,
        migration::tests::{Extended, legacy},
    },
    db::{self, Pool},
};
use std::{fs, path::Path};

const LABEL: &str = "catalog.Tag";
const COPY: &str = "catalog.copy_name";
const SEED: &str = "catalog.required_seed";

#[derive(Model)]
#[model(name = "catalog.Tag", table = "catalog_tag")]
struct Current {
    id: Key<Self>,
    slug: Option<String>,
    note: Option<String>,
}

#[derive(Model)]
#[model(name="catalog.Tag", table="catalog_tag", check(slug.is_not_null()))]
struct Checked {
    id: Key<Self>,
    slug: Option<String>,
    note: Option<String>,
}

async fn copy_name(mut db: Historical<'_>) -> Result<()> {
    let mut after = None;
    loop {
        let rows = db.page(LABEL, after, 8).await?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            after = Some(row.id());
            let name = row.text("name")?.ok_or(Error::Storage)?;
            db.update(
                LABEL,
                row.id(),
                &[("slug", HistoricalValue::Text(name.into()))],
            )
            .await?;
        }
    }
    Ok(())
}

fn program() -> DataMigration {
    DataMigration::new(COPY, 1, &[LABEL], |db| Box::pin(copy_name(db))).source("copy_name")
}

fn registered(base: App) -> App {
    base.data_migration(program().skip_on_empty())
        .data_migration(DataMigration::new(SEED, 1, &[LABEL], |mut db| {
            Box::pin(async move {
                db.insert(LABEL, &[("slug", HistoricalValue::Text("seed".into()))])
                    .await?;
                Ok(())
            })
        }))
}

fn history(base: &impl Fn() -> App, root: &Path) -> Result<Project> {
    let files = root.join("migrations");
    fs::create_dir_all(&files)?;
    legacy(&files)?;
    let old = registered(base()).model::<Extended>().project(root)?;
    old.migrations().make()?.unwrap();
    old.migrations().make_data(COPY, 1)?.unwrap();
    let current = registered(base()).model::<Current>().project(root)?;
    current
        .migrations()
        .make_with(&[Upgrade::drop_column::<Current>("name")])?
        .unwrap();
    Ok(current)
}

#[test]
fn replacement_is_a_verified_sidecar_and_never_infers_empty_callbacks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = history(&|| App::new("Shop"), dir.path())?;
    let current = project.migrations();
    let root = dir.path().join("migrations");
    let legacy = Migrations::new(&root)
        .model::<Current>()
        .data_migration(program());
    legacy.check_history()?;
    assert!(legacy.squash(4).is_err());
    assert!(current.preview_squash(1).is_err());
    assert!(current.preview_squash(5).is_err());
    let preview = current.preview_squash(4)?;
    assert!(!root.join("squash").exists());
    let reported: serde_json::Value = serde_json::from_str(&preview)?;
    assert_eq!(reported["through"], 4);
    assert_eq!(reported["replaces"].as_array().unwrap().len(), 4);
    assert_eq!(reported["skipped_on_empty"][0]["name"], COPY);
    assert_eq!(reported["create"].as_array().unwrap().len(), 1);
    let manifest = current.squash(4)?;
    assert_eq!(fs::read_to_string(&manifest)?, preview);
    assert!(current.squash(4).is_err());
    current.check_history()?;
    assert!(legacy.check_history().is_err());
    fs::write(&manifest, preview.replace(COPY, SEED))?;
    assert!(current.check_history().is_err());
    fs::write(&manifest, preview)?;
    let end = root.join("000004.json");
    let mut amended = fs::read(&end)?;
    amended.push(b' ');
    fs::write(&end, amended)?;
    assert!(current.check_history().is_err());
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
    compact: bool,
) -> Result<()> {
    let project = history(base, root)?;
    let files = root.join("migrations");
    let originals = (1..=4)
        .map(|id| {
            let path = files.join(format!("{id:06}.json"));
            fs::read(&path).map(|bytes| (path, bytes))
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    assert!(project.migration_squashed("plan").await.is_err());
    if !compact {
        project.migration_to("apply", 1).await?;
        db::query("INSERT INTO catalog_tag(name) VALUES ('preserved')")
            .execute(pool)
            .await?;
    }
    let first = project.migrations().squash(4)?;
    if compact {
        let plan = project.migration_squashed("plan").await?;
        assert!(
            plan.contains("Squashed installation through 000004") && !plan.contains(COPY),
            "{plan}"
        );
        assert!(project.migration_command("plan").await?.contains(COPY));
        #[cfg(feature = "mysql")]
        if let Pool::MySql(p, _) = pool {
            crate::data::migration::server::tests::interrupt_squash(p, project.migrations())
                .await?;
            assert!(
                project
                    .migration_command("status")
                    .await?
                    .contains("observed=1/1")
            );
            // Recover the compact install with the ordinary apply command.
            project.migration_command("apply").await?;
        } else {
            project.migration_squashed("apply").await?;
        }
        #[cfg(not(feature = "mysql"))]
        project.migration_squashed("apply").await?;
        db::query("INSERT INTO catalog_tag(slug) VALUES ('preserved')")
            .execute(pool)
            .await?;
    } else {
        assert!(project.migration_squashed("apply").await.is_err());
        assert!(project.migration_command("plan").await?.contains(COPY));
        project.migration_command("apply").await?;
        assert!(project.migration_squashed("apply").await.is_err());
    }
    let ids = || db::query_scalar::<i64>("SELECT id FROM nuages_migrations ORDER BY id");
    let prefix = if compact { vec![4] } else { vec![1, 2, 3, 4] };
    assert_eq!(ids().fetch_all(pool).await?, prefix);
    let app = project.start().await?;
    let mut tx = app.snapshot().await?;
    let tag = tx.one(&Current::query()).await?;
    assert_eq!((tag.id.get(), tag.slug.as_deref()), (1, Some("preserved")));
    tx.commit().await?;
    app.close().await;
    assert!(project.migration_to("revert", 3).await.is_err());

    // A newer manifest cannot replace a path already in use.
    let next = registered(base()).model::<Checked>().project(root)?;
    next.migrations().make()?.unwrap();
    next.migrations().squash(5)?;
    next.migration_to("apply", 5).await?;
    next.migration_to("revert", 4).await?;
    assert_eq!(ids().fetch_all(pool).await?, prefix);
    let bytes = fs::read(&first)?;
    fs::remove_file(&first)?;
    assert_eq!(next.migration_command("status").await.is_err(), compact);
    fs::write(&first, bytes)?;

    // A seed in the suffix executes exactly once on both installations.
    next.migrations().make_data(SEED, 1)?.unwrap();
    assert!(next.migrations().squash(6).is_err());
    next.migration_command("apply").await?;
    next.migration_command("apply").await?;
    let mut expected = prefix;
    expected.extend([5, 6]);
    assert_eq!(ids().fetch_all(pool).await?, expected);
    let values: Vec<(i64, String)> = db::query_as("SELECT id, slug FROM catalog_tag ORDER BY id")
        .fetch_all(pool)
        .await?;
    assert_eq!(values, [(1, "preserved".into()), (2, "seed".into())]);
    pool.migrate(next.migrations(), "check").await?;
    for (path, bytes) in originals {
        assert_eq!(fs::read(path)?, bytes);
    }
    db::query("ALTER TABLE catalog_tag ADD COLUMN surprise INTEGER")
        .execute(pool)
        .await?;
    assert!(next.migration_command("apply").await.is_err());
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn full_and_replacement_installations_converge_without_rewriting_ids() -> Result<()> {
    for compact in [false, true] {
        let dir = tempfile::tempdir()?;
        fs::create_dir(dir.path().join(".local"))?;
        let pool = db::Database::sqlite()
            .connect(dir.path(), 1, db::Open::Apply)
            .await?;
        exercise(&pool, &|| App::new("Shop"), dir.path(), compact).await?;
        pool.close().await;
    }
    Ok(())
}
