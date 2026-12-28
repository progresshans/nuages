//! The same user-facing commands against all three real engines. A later
//! reporting change must survive a targeted reverse through other apps.
use crate::{
    App, Error, Result,
    data::{
        AppMigration, DataMigration, Historical, HistoricalValue, Key, MigrationState, Model, Ref,
    },
    db::{self, Dialect, Pool},
};
use std::{fs, path::Path};

macro_rules! order {
    ($name:ident $(,$rule:meta)*) => {
        #[derive(Model)]
        #[model(name = "orders.Order", table = "graph_order" $(,$rule)*)]
        struct $name {
            id: Key<Self>,
            amount: i64,
        }
    };
}
order!(Order);
order!(IndexedOrder, index(amount));

macro_rules! shipment {
    ($name:ident $(,$rule:meta)*) => {
        #[derive(Model)]
        #[model(name = "shipping.Shipment", table = "graph_shipment" $(,$rule)*)]
        struct $name {
            id: Key<Self>,
            #[column(on_delete = Restrict)]
            purchase: Ref<Order>,
            weight: i64,
        }
    };
}
shipment!(Shipment);
shipment!(GuardedShipment, check(weight >= 0));

#[derive(Model)]
#[model(name = "reports.Report", table = "graph_report")]
struct Report {
    id: Key<Self>,
    serial: i64,
}

#[derive(Model)]
#[model(name = "reports.Report", table = "graph_report")]
struct UniqueReport {
    id: Key<Self>,
    #[column(unique)]
    serial: i64,
}

#[derive(Model)]
#[model(name = "archive.Batch", table = "graph_archive")]
struct Archive {
    id: Key<Self>,
    data: String,
}

async fn adjust(mut db: Historical<'_>, from: i64, to: i64) -> Result<()> {
    let rows = db.page(Order::NAME, None, 2).await?;
    let [row] = rows.as_slice() else {
        return Err(Error::Storage);
    };
    if row.integer("amount")? != Some(from) {
        return Err(Error::Invalid("unexpected order amount"));
    }
    db.update(
        Order::NAME,
        row.id(),
        &[("amount", HistoricalValue::Integer(to))],
    )
    .await
}

fn declare(app: App) -> App {
    app.model::<IndexedOrder>()
        .model::<GuardedShipment>()
        .model::<UniqueReport>()
        .model::<Archive>()
        .data_migration(
            DataMigration::new("orders.adjust", 1, &[Order::NAME], |db| {
                Box::pin(adjust(db, 100, 101))
            })
            .reverse(|db| Box::pin(adjust(db, 101, 100))),
        )
}

type Receipt = (i64, String, String, i64, i64, String, String);

async fn ledger(pool: &Pool) -> Result<Vec<Receipt>> {
    let sql = if pool.dialect() == Dialect::Sqlite {
        "SELECT id,checksum,status,completed_steps,applied_at,'','' FROM nuages_migrations ORDER BY id"
    } else {
        "SELECT id,checksum,status,completed_steps,applied_at,ddl_checksum,catalog_checksum FROM nuages_migrations ORDER BY id"
    };
    Ok(db::query_as(sql).fetch_all(pool).await?)
}

async fn state(pool: &Pool) -> Result<(i64, i64, i64)> {
    Ok(db::query_as(
        "SELECT o.amount,s.weight,r.serial FROM graph_order o
         JOIN graph_shipment s ON s.purchase_id=o.id
         JOIN graph_report r ON r.id=1 WHERE o.id=1 AND s.id=1",
    )
    .fetch_one(pool)
    .await?)
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    path: &Path,
) -> Result<()> {
    let previous = base()
        .model::<Order>()
        .model::<Shipment>()
        .model::<Report>()
        .project(path)?;
    let original = previous.migrations().make()?.unwrap();
    let bytes = fs::read(&original)?;
    previous.migration_command("apply").await?;
    for statement in [
        "INSERT INTO graph_order(amount) VALUES (100)",
        "INSERT INTO graph_shipment(purchase_id, weight) VALUES (1, -1)",
        "INSERT INTO graph_report(serial) VALUES (700)",
    ] {
        db::query(statement).execute(pool).await?;
    }

    let current = declare(base()).project(path)?;
    let files = current.migrations();
    let changes = [
        AppMigration::new("orders", "index"),
        AppMigration::new("orders", "adjust").data("orders.adjust", 1),
        AppMigration::new("shipping", "guard").depends_on("orders", "adjust"),
        AppMigration::new("reports", "unique"),
        AppMigration::new("archive", "batch").depends_on("orders", "adjust"),
    ];
    for change in &changes {
        files.make_app(change)?.unwrap();
    }
    files.check_history()?;
    let plan = current.migration_app("plan", "shipping", "guard").await?;
    assert!(
        plan.contains("orders.adjust")
            && !plan.contains("reports.unique")
            && !plan.contains("archive.batch")
    );
    // The final CHECK rejects an old negative weight. Transactional engines
    // roll back the entire request. MySQL retains completed migrations.
    assert!(
        current
            .migration_app("apply", "shipping", "guard")
            .await
            .is_err()
    );
    let amount = if pool.dialect() == Dialect::MySql {
        101
    } else {
        100
    };
    assert_eq!(state(pool).await?, (amount, -1, 700));
    db::query("UPDATE graph_shipment SET weight=5 WHERE id=1")
        .execute(pool)
        .await?;
    let reopened = declare(base()).project(path)?;
    reopened.migration_app("apply", "shipping", "guard").await?;
    assert_eq!(state(pool).await?, (101, 5, 700));
    reopened.migration_app("apply", "reports", "unique").await?;
    let before = ledger(pool).await?;
    assert_eq!(before.len(), 5);
    assert!(reopened.start().await.is_err());
    let reverse = reopened
        .migration_app("plan-reverse", "orders", "index")
        .await?;
    let sequence =
        ["shipping.guard", "orders.adjust", "orders.index"].map(|id| reverse.find(id).unwrap());
    assert!(sequence.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(!reverse.contains("reports.unique") && !reverse.contains("archive.batch"));

    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != Dialect::Sqlite {
        let selection = files.named_target("orders", "index", true)?;
        super::super::super::server::tests::interrupt_app_undo(pool, &selection).await?;
        if pool.dialect() == Dialect::MySql {
            let status = reopened.migration_command("status").await?;
            assert!(
                status.contains("unapplying") && status.contains("observed=1/"),
                "{status}"
            );
            let error = reopened.migration_command("apply").await.unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("migrations revert --unapply shipping.guard"),
                "{error}"
            );
        }
    }
    reopened.migration_app("revert", "orders", "index").await?;
    let after = ledger(pool).await?;
    assert_eq!(after.len(), 8);
    assert_eq!(after[..before.len()], before);
    let status = reopened.migration_command("status").await?;
    assert_eq!(
        status
            .lines()
            .filter(|line| line.contains(" unapplied "))
            .count(),
        3
    );
    assert!(
        status
            .lines()
            .any(|line| line.contains(" applied ") && line.ends_with("reports.unique"))
    );
    assert_eq!(state(pool).await?, (100, 5, 700));
    // A retry does not repeat the data callback. The shipping guard was
    // removed, yet the independent report constraint must still be live.
    reopened.migration_app("revert", "orders", "index").await?;
    assert_eq!(ledger(pool).await?, after);
    db::query("UPDATE graph_shipment SET weight=-1 WHERE id=1")
        .execute(pool)
        .await?;
    assert!(
        db::query("INSERT INTO graph_report(serial) VALUES (700)")
            .execute(pool)
            .await
            .is_err()
    );
    db::query("UPDATE graph_shipment SET weight=5 WHERE id=1")
        .execute(pool)
        .await?;
    assert!(reopened.migration_command("revert").await.is_err());
    reopened.migration_app("apply", "shipping", "guard").await?;
    assert_eq!(state(pool).await?, (101, 5, 700));
    reopened.migration_command("apply").await?;
    pool.migrate(files, "check").await?;
    let complete = ledger(pool).await?;
    assert_eq!(complete.len(), 12);
    assert_eq!(complete[..after.len()], after);
    // Now archive.batch is installed. Preflight the whole closure before
    // invoking even the first callback or issuing any DDL.
    let error = reopened
        .migration_app("revert", "orders", "index")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("irreversible"), "{error}");
    assert_eq!(ledger(pool).await?, complete);
    assert_eq!(state(pool).await?, (101, 5, 700));
    assert_eq!(fs::read(original)?, bytes);
    let app = reopened.start().await?;
    app.close().await;
    #[cfg(feature = "postgres")]
    if pool.dialect() == Dialect::Postgres {
        // Repeat the real truncated-name collision through the independent
        // journal and verify the original key names, not just uniqueness.
        super::super::super::key_tests::colliding_names(pool, files).await?;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn selective_unapply_preserves_later_unrelated_data_and_ledger() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 2, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("App migrations"), root.path()).await?;
    pool.close().await;
    Ok(())
}

// Cover a numbered schema and an app index with one installation. Later
// additions deliberately change the global order, but must not change the
// original checkpoint or the identities used by named inverses.
pub(in crate::data::migration) async fn exercise_squashed(
    pool: &Pool,
    base: &impl Fn() -> App,
    path: &Path,
) -> Result<()> {
    use crate::data::MigrationId;
    base()
        .model::<Order>()
        .model::<Report>()
        .project(path)?
        .migrations()
        .make()?
        .unwrap();
    let project = base()
        .model::<IndexedOrder>()
        .model::<Report>()
        .project(path)?;
    let files = project.migrations();
    files
        .make_app(&AppMigration::new("orders", "index"))?
        .unwrap();
    let index = "orders.index".parse::<MigrationId>()?;
    let checkpoint = files.squash(index.clone())?;
    let first = fs::read_to_string(&checkpoint)?;
    let plan = project.migration_squashed("plan").await?;
    assert!(
        plan.contains("Squashed installation through 000002"),
        "{plan}"
    );
    #[cfg(feature = "mysql")]
    if let Pool::MySql(p, _) = pool {
        super::super::super::server::tests::interrupt_squash(p, files).await?;
        let status = project.migration_status().await?;
        let compact = &status.entries[0];
        assert_eq!(compact.state, MigrationState::Applying);
        let retry = compact.recovery.as_ref().unwrap();
        assert_eq!((retry.recorded, retry.observed), (0, 1));
        assert_eq!(retry.plan, "migrations plan --target orders.index");
        assert_eq!(retry.resume, "migrations apply --target orders.index");
        project.migration_app("plan", "orders", "index").await?;
        project.migration_app("apply", "orders", "index").await?;
    } else {
        project.migration_squashed("apply").await?;
    }
    #[cfg(not(feature = "mysql"))]
    project.migration_squashed("apply").await?;
    let initial = ledger(pool).await?;
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0].0, 2);
    db::query("INSERT INTO graph_order(amount) VALUES (100)")
        .execute(pool)
        .await?;
    db::query("INSERT INTO graph_report(serial) VALUES (700)")
        .execute(pool)
        .await?;
    let next = base()
        .model::<IndexedOrder>()
        .model::<UniqueReport>()
        .model::<Archive>()
        .project(path)?;
    let files = next.migrations();
    files
        .make_app(&AppMigration::new("archive", "batch"))?
        .unwrap();
    files
        .make_app(&AppMigration::new("reports", "unique").depends_on("orders", "index"))?
        .unwrap();
    assert_eq!(files.preview_squash(index)?, first);
    files.squash([
        "reports.unique".parse::<MigrationId>()?,
        "archive.batch".parse()?,
    ])?;
    let plan = next.migration_app("plan", "reports", "unique").await?;
    assert!(
        plan.contains("reports.unique")
            && !plan.contains("archive.batch")
            && !plan.contains("orders.index"),
        "{plan}"
    );
    next.migration_app("apply", "reports", "unique").await?;
    let applied = ledger(pool).await?;
    assert_eq!(applied.len(), 2);
    assert_eq!(applied[0], initial[0]);
    let report = next.migration_status().await?;
    assert_eq!(report.squashed_through, Some(2));
    assert_eq!(report.squashed_apps.len(), 1);
    assert_eq!(report.squashed_apps[0].to_string(), "orders.index");
    assert_eq!(report.entries[1].state, MigrationState::Applied);
    assert_eq!(report.entries[2].state, MigrationState::Pending);
    assert_eq!(
        report.entries[2].app.as_ref().unwrap().to_string(),
        "archive.batch"
    );
    let error = next
        .migration_app("revert", "orders", "index")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("squashed"), "{error}");
    assert_eq!(ledger(pool).await?, applied);
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != Dialect::Sqlite {
        let selection = files.named_target("reports", "unique", true)?;
        super::super::super::server::tests::interrupt_app_undo(pool, &selection).await?;
    }
    if pool.dialect() == Dialect::MySql {
        let report = next.migration_status().await?;
        let inverse = &report.entries[2];
        assert_eq!(inverse.state, MigrationState::Unapplying);
        assert_eq!(inverse.undo_of, Some(3));
        let retry = inverse.recovery.as_ref().unwrap();
        assert_eq!(retry.plan, "migrations plan --unapply reports.unique");
        assert_eq!(retry.resume, "migrations revert --unapply reports.unique");
        next.migration_app("plan-reverse", "reports", "unique")
            .await?;
    }
    next.migration_app("revert", "reports", "unique").await?;
    let report = next.migration_status().await?;
    assert_eq!(report.entries[1].state, MigrationState::Unapplied);
    assert_eq!(report.entries[2].state, MigrationState::Applied);
    assert_eq!(report.entries[2].undo_of, Some(report.entries[1].id));
    assert!(report.entries.iter().all(|entry| entry.recovery.is_none()));
    let reversed = ledger(pool).await?;
    assert_eq!(reversed.len(), 3);
    assert_eq!(reversed[..2], applied);
    next.migration_command("apply").await?;
    pool.migrate(files, "check").await?;
    let final_rows = ledger(pool).await?;
    assert_eq!(final_rows.len(), 5);
    assert_eq!(final_rows[..3], reversed);
    let values: (i64, i64) =
        db::query_as("SELECT amount,serial FROM graph_order CROSS JOIN graph_report")
            .fetch_one(pool)
            .await?;
    assert_eq!(values, (100, 700));
    assert!(
        db::query("INSERT INTO graph_report(serial) VALUES (700)")
            .execute(pool)
            .await
            .is_err()
    );
    fs::remove_file(&checkpoint)?;
    assert!(next.migration_command("status").await.is_err());
    fs::write(checkpoint, first)?;
    next.start().await?.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn named_squash_stays_pinned_across_selective_apply_and_undo() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 2, db::Open::Apply)
        .await?;
    exercise_squashed(&pool, &|| App::new("App squash"), root.path()).await?;
    pool.close().await;
    Ok(())
}
