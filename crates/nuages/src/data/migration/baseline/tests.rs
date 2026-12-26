use crate::{
    App, Database, Error, Project, Result,
    data::{JsonDocument, Key, Model, Ref},
    db::{self, Dialect, Open, Pool},
};
use std::{fs, path::Path};

#[derive(Model)]
#[model(name = "store.Warehouse", table = "existing_warehouse")]
struct Warehouse {
    id: Key<Self>,
    #[column(max_len = 25, unique)]
    code: String,
}

macro_rules! stock {
    ($name:ident $(,$rule:meta)*) => {
        #[derive(Model)]
        #[model(name="store.Stock",table="existing_stock",check(units >= 0) $(,$rule)*)]
        struct $name {
            id: Key<Self>,
            #[column(on_delete=Restrict)]
            warehouse: Ref<Warehouse>,
            #[column(default=3)]
            units: i64,
            details: Option<JsonDocument>,
        }
    }
}
stock!(Stock);
stock!(Indexed, index(units));

fn app(base: App) -> App {
    base.model::<Warehouse>().model::<Stock>()
}

async fn reject(project: &Project, reference: Option<&Database>) -> Result<()> {
    assert!(project.preview_baseline(reference).await.is_err());
    assert!(project.baseline(reference).await.is_err());
    Ok(())
}

async fn extra_index(pool: &Pool, create: bool) -> Result<()> {
    let sql = if create {
        "CREATE INDEX unexpected ON existing_stock(units)"
    } else if pool.dialect() == Dialect::MySql {
        "DROP INDEX unexpected ON existing_stock"
    } else {
        "DROP INDEX unexpected"
    };
    db::query(sql).execute(pool).await?;
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
    reference: Option<&Database>,
) -> Result<()> {
    let project = app(base()).project(root)?;
    let migrations = project.migrations();
    migrations.make()?;
    let file = root.join("migrations/000001.json");
    let original = fs::read(&file)?;
    match pool.dialect() {
        Dialect::Sqlite => {
            let history = migrations.ready()?;
            let initial = &history.entries[0].0;
            for sql in initial.after.sqlite_steps(&initial.operations)? {
                db::query(sql).execute(pool).await?;
            }
        }
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        _ => crate::data::migration::server::tests::baseline_tables(pool, migrations).await?,
        #[cfg(not(any(feature = "postgres", feature = "mysql")))]
        _ => return Err(Error::Internal),
    };
    db::query("INSERT INTO existing_warehouse(code) VALUES ('west')")
        .execute(pool)
        .await?;
    db::query("INSERT INTO existing_stock(warehouse_id,details) VALUES (1,'{}'), (1,NULL)")
        .execute(pool)
        .await?;
    db::query("DELETE FROM existing_stock WHERE id=2")
        .execute(pool)
        .await?;

    if let Some(source) = reference {
        // Neither a missing reference nor an empty database qualifies.
        reject(&project, None).await?;
        reject(&project, reference).await?;
        let installed = source.connect(root, 1, Open::Apply).await?;
        installed.migrate(migrations, "apply").await?;
        extra_index(&installed, true).await?;
        reject(&project, reference).await?;
        extra_index(&installed, false).await?;
        installed.migrate(migrations, "check").await?;
        installed.close().await;
    }
    extra_index(pool, true).await?;
    reject(&project, reference).await?;
    extra_index(pool, false).await?;

    // Valid column type, invalid application value. Don't expose its payload.
    db::query("UPDATE existing_stock SET details='hidden-broken-document'")
        .execute(pool)
        .await?;
    let failure = project.preview_baseline(reference).await.unwrap_err();
    assert!(!failure.to_string().contains("hidden-broken-document"));
    assert!(project.baseline(reference).await.is_err());
    db::query("UPDATE existing_stock SET details='{}'")
        .execute(pool)
        .await?;

    match pool.dialect() {
        Dialect::Sqlite => {
            db::query("CREATE TRIGGER extra BEFORE UPDATE ON existing_stock BEGIN SELECT 1; END")
                .execute(pool)
                .await?;
            reject(&project, None).await?;
            db::query("DROP TRIGGER extra").execute(pool).await?;
            db::query("UPDATE sqlite_sequence SET seq=0 WHERE name='existing_stock'")
                .execute(pool)
                .await?;
            reject(&project, None).await?;
            db::query("UPDATE sqlite_sequence SET seq=2 WHERE name='existing_stock'")
                .execute(pool)
                .await?;
            db::query("PRAGMA foreign_keys=OFF").execute(pool).await?;
            db::query("UPDATE existing_stock SET warehouse_id=999")
                .execute(pool)
                .await?;
            db::query("PRAGMA foreign_keys=ON").execute(pool).await?;
            reject(&project, None).await?;
            db::query("UPDATE existing_stock SET warehouse_id=1")
                .execute(pool)
                .await?;
        }
        Dialect::Postgres => {
            db::query("ALTER TABLE existing_stock ALTER COLUMN units SET DEFAULT 5")
                .execute(pool)
                .await?;
            reject(&project, reference).await?;
            db::query("ALTER TABLE existing_stock ALTER COLUMN units SET DEFAULT 3")
                .execute(pool)
                .await?;
            db::query("SELECT setval(pg_get_serial_sequence('existing_stock','id'),1,false)")
                .execute(pool)
                .await?;
            reject(&project, reference).await?;
            db::query("SELECT setval(pg_get_serial_sequence('existing_stock','id'),2,true)")
                .execute(pool)
                .await?;
        }
        Dialect::MySql => {
            db::query("ALTER TABLE existing_stock ALTER COLUMN units SET DEFAULT 5")
                .execute(pool)
                .await?;
            reject(&project, reference).await?;
            db::query("ALTER TABLE existing_stock ALTER COLUMN units SET DEFAULT 3")
                .execute(pool)
                .await?;
            #[cfg(feature = "mysql")]
            if let Pool::MySql(db, _) = pool {
                let mut conn = db.acquire().await?;
                conn.close_on_drop();
                for sql in [
                    "SET FOREIGN_KEY_CHECKS=0",
                    "UPDATE existing_stock SET warehouse_id=999",
                    "SET FOREIGN_KEY_CHECKS=1",
                ] {
                    sqlx::query(sql).execute(&mut *conn).await?;
                }
            }
            reject(&project, reference).await?;
            db::query("UPDATE existing_stock SET warehouse_id=1")
                .execute(pool)
                .await?;
        }
    }

    let preview = project.preview_baseline(reference).await?;
    assert!(preview.contains("2 tables, 2 rows"), "{preview}");
    assert!(
        db::query("SELECT id FROM nuages_migrations")
            .execute(pool)
            .await
            .is_err()
    );
    if pool.dialect() == Dialect::MySql {
        // A look-alike empty journal must fail. A previously committed, exact
        // journal with no completion row is safe to finish after a disconnect.
        db::query("CREATE TABLE nuages_migrations (id BIGINT PRIMARY KEY) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin COMMENT 'nuages:history:1'").execute(pool).await?;
        reject(&project, reference).await?;
        db::query("DROP TABLE nuages_migrations")
            .execute(pool)
            .await?;
        project.baseline(reference).await?;
        pool.migrate(migrations, "check").await?;
        // Reproduce the DDL/record boundary on this disposable fixture.
        db::query("DELETE FROM nuages_migrations WHERE id=1")
            .execute(pool)
            .await?;
        project.preview_baseline(reference).await?;
    }
    project.baseline(reference).await?;
    reject(&project, reference).await?;
    let records: Vec<i64> = db::query_scalar("SELECT id FROM nuages_migrations")
        .fetch_all(pool)
        .await?;
    assert_eq!(records, [1]);
    assert_eq!(fs::read(file)?, original);
    if pool.dialect() == Dialect::Sqlite {
        let mode: String = db::query_scalar("PRAGMA journal_mode")
            .fetch_one(pool)
            .await?;
        assert_eq!(mode, "delete");
    }
    let next = base()
        .model::<Warehouse>()
        .model::<Indexed>()
        .project(root)?;
    next.migrations().make()?.unwrap();
    assert!(next.baseline(reference).await.is_err());
    next.migration_command("apply").await?;
    db::query("INSERT INTO existing_stock(warehouse_id,units) VALUES (1,8)")
        .execute(pool)
        .await?;
    let rows: Vec<(i64, i64, i64)> =
        db::query_as("SELECT id,warehouse_id,units FROM existing_stock ORDER BY id")
            .fetch_all(pool)
            .await?;
    assert_eq!(rows, [(1, 1, 3), (3, 1, 8)]);
    assert!(matches!(
        db::query("DELETE FROM existing_warehouse WHERE id=1")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    next.start().await?.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn exact_ddl_and_existing_rows_are_required_before_adoption() -> Result<()> {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let dir = tempfile::tempdir()?;
    let project = app(App::new("Inventory")).project(dir.path())?;
    let path = project.database_path().unwrap();
    project.migrations().make()?.unwrap();
    reject(&project, None).await?;
    assert!(!path.exists());
    fs::create_dir_all(path.parent().unwrap())?;
    let options = SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(true)
        .create_if_missing(true);
    let pool = Pool::Sqlite(
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?,
        crate::Metrics::default(),
    );
    exercise(&pool, &|| App::new("Inventory"), dir.path(), None).await?;
    pool.close().await;
    Ok(())
}
