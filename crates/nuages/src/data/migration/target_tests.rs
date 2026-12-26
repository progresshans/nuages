use crate::{
    App, Error, Project, Result,
    data::{Key, Model},
    db::{self, Pool},
};
use std::path::Path;

macro_rules! stock {
    ($model:ident $(,$meta:meta)*) => {
        #[derive(Model)]
        #[model(name = "store.Item", table = "version_item" $(,$meta)*)]
        struct $model {
            id: Key<Self>,
            #[column(max_len = 16)]
            sku: String,
            units: i64,
        }
    };
}
stock!(Original);
stock!(Indexed, index(sku));
stock!(Checked, index(sku), check(units >= 0));
stock!(Strict, index(sku), check(units >= 2));

async fn installed(project: &Project, target: usize) -> Result<()> {
    let status = project.migration_command("status").await?;
    assert_eq!(status.lines().count(), 4);
    for (index, line) in status.lines().enumerate() {
        let state = if index < target { "applied" } else { "pending" };
        assert!(
            line.starts_with(&format!("{:06} {state} ", index + 1)),
            "{line}"
        );
    }
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    path: &Path,
) -> Result<()> {
    let mut files = Vec::new();
    for project in [
        base().model::<Original>().project(path)?,
        base().model::<Indexed>().project(path)?,
        base().model::<Checked>().project(path)?,
        base().model::<Strict>().project(path)?,
    ] {
        let file = project.migrations().make()?.unwrap();
        files.push((file.clone(), std::fs::read(file)?));
    }
    let project = base().model::<Strict>().project(path)?;
    assert!(project.migration_to("apply", 5).await.is_err());
    assert!(project.migration_to("revert", 1).await.is_err());
    assert!(project.migration_to("status", 1).await.is_err());
    installed(&project, 0).await?;
    let plan = project.migration_to("plan", 1).await?;
    assert!(plan.contains("000001 irreversible"));
    assert!(!plan.contains("000002 reversible"));
    project.migration_to("apply", 1).await?;
    installed(&project, 1).await?;
    assert!(project.start().await.is_err());
    db::query("INSERT INTO version_item(sku,units) VALUES ('A',1)")
        .execute(pool)
        .await?;
    let plan = project.migration_to("plan", 3).await?;
    assert!(plan.contains("000002 reversible") && plan.contains("000003 reversible"));
    assert!(!plan.contains("000004 reversible"));
    project.migration_to("apply", 3).await?;
    assert!(
        project
            .migration_to("apply", 3)
            .await?
            .contains("0 migration")
    );
    assert!(project.migration_to("apply", 2).await.is_err());
    assert!(project.migration_to("revert", 4).await.is_err());
    assert!(project.migration_to("apply", 4).await.is_err());
    installed(&project, 3).await?;
    db::query("UPDATE version_item SET units=2 WHERE id=1")
        .execute(pool)
        .await?;
    project.migration_to("apply", 4).await?;
    installed(&project, 4).await?;

    // An irreversible first file must block the entire request before any
    // of the three later reversible steps, including on MySQL.
    for verb in ["plan-reverse", "revert"] {
        let err = project.migration_to(verb, 0).await.unwrap_err();
        assert!(matches!(err, Error::Schema(ref s) if s.contains("irreversible")));
    }
    installed(&project, 4).await?;
    let plan = project.migration_to("plan-reverse", 1).await?;
    let markers = [
        "000004 reversible",
        "000003 reversible",
        "000002 reversible",
    ]
    .map(|m| plan.find(m).unwrap());
    assert!(markers.windows(2).all(|p| p[0] < p[1]));
    assert!(
        project
            .migration_to("revert", 1)
            .await?
            .contains("3 migration")
    );
    installed(&project, 1).await?;
    assert!(
        project
            .migration_to("revert", 1)
            .await?
            .contains("0 migration")
    );
    db::query("INSERT INTO version_item(sku,units) VALUES ('B',-1)")
        .execute(pool)
        .await?;
    project.migration_to("apply", 2).await?;
    assert!(project.migration_to("plan", 3).await.is_err());
    installed(&project, 2).await?;
    db::query("UPDATE version_item SET units=5 WHERE sku='B'")
        .execute(pool)
        .await?;
    project.migration_command("apply").await?;
    project.migration_command("revert").await?;
    installed(&project, 3).await?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.snapshot().await?;
    let rows = tx.all(&Strict::query()).await?;
    assert_eq!(
        rows.iter()
            .map(|r| (r.id.get(), r.sku.as_str(), r.units))
            .collect::<Vec<_>>(),
        [(1, "A", 2), (2, "B", 5)]
    );
    tx.commit().await?;
    app.close().await;
    for (file, bytes) in files {
        assert_eq!(std::fs::read(file)?, bytes);
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn forward_and_reverse_to_a_version_with_existing_data() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("Migration"), root.path()).await?;
    pool.close().await;
    Ok(())
}
