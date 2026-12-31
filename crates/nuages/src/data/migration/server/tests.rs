//! Run exactly once in a fresh database supplied by ./db test.
pub(in crate::data::migration) mod account;
#[cfg(feature = "mysql")]
mod created;
#[path = "../../../../tests/support/phase.rs"]
mod phase;
use super::super::{composite, upgrade_tests};
use super::{
    super::tests::{Extended, Tag, legacy},
    Dialect, Error, Plan, Result,
};
use crate::{
    App,
    data::{Filter, Key, Model, QuerySet, Ref},
    db::{Database, Open, Pool},
};
use phase::phase;
use sqlx::AssertSqlSafe;
use std::env;
use tempfile::tempdir;

#[cfg(feature = "mysql")]
#[test]
fn secondary_indexes_on_tuple_keys_do_not_require_an_identity() -> Result<()> {
    use crate::data::Migrations;
    macro_rules! record {
        ($model:ident $(, $index:meta)?) => {
            #[allow(dead_code)]
            #[derive(Model)]
            #[model(name = "stock.Row", table = "stock_row", primary_key(zone, bin) $(, $index)?)]
            struct $model {
                #[column(max_len = 64)]
                zone: String,
                bin: i64,
                units: i64,
            }
        }
    }
    record!(Old);
    record!(Indexed, index(units));
    let root = tempdir()?;
    let before = Migrations::new(root.path()).composite::<Old>();
    before.make()?;
    let after = Migrations::new(root.path()).composite::<Indexed>();
    after.make()?;
    for dialect in [Dialect::MySql, Dialect::Postgres] {
        let plan = Plan::compile(after.ready()?, dialect)?;
        assert!(
            plan.batches[0]
                .steps
                .iter()
                .any(|s| s.sql.contains("PRIMARY KEY (\"zone\", \"bin\")"))
        );
        let added = &plan.batches[1];
        assert!(!added.steps.is_empty() && !added.inverse.is_empty());
        if dialect == Dialect::MySql {
            for step in added.steps.iter().chain(&added.inverse) {
                let super::Target::Keys(alter) = &step.target else {
                    return Err(Error::Internal);
                };
                assert!(!alter.auto_increment);
            }
        }
    }
    Ok(())
}

#[derive(Model)]
#[model(name = "catalog.Link", table = "catalog_link")]
struct Link {
    id: Key<Link>,
    #[column(on_delete=Restrict)]
    tag: Ref<Extended>,
}

fn isolated(variable: &str) -> Result<Database> {
    let invalid = || Error::Invalid("use ./db test with a disposable loopback database");
    let raw = env::var(variable).map_err(|_| invalid())?;
    let url = url::Url::parse(&raw).map_err(|_| invalid())?;
    let database = url.path().strip_prefix('/').ok_or_else(invalid)?;
    let suffix = database.strip_prefix("rwft").ok_or_else(invalid)?;
    if url.host_str() != Some("127.0.0.1")
        || suffix.len() != 20
        || !suffix.bytes().all(|b| b.is_ascii_hexdigit())
        || url.username() != database
    {
        return Err(invalid());
    }
    let db = Database::from_url(&raw)?;
    match (env::var("NUAGES_TEST_ENGINE").as_deref(), db.dialect()) {
        (Ok("pg"), Dialect::Postgres) | (Ok("mysql"), Dialect::MySql) => Ok(db),
        _ => Err(invalid()),
    }
}

// Independently install only user DDL. The candidate has never carried
// migration records, and the reference is installed by the normal runner.
pub(in crate::data::migration) async fn baseline_tables(
    pool: &Pool,
    migrations: &super::Migrations,
) -> Result<()> {
    let plan = Plan::compile(migrations.ready()?, pool.dialect())?;
    for step in &plan.batches[0].steps {
        crate::db::query(step.sql.clone()).execute(pool).await?;
    }
    Ok(())
}

async fn raw(pool: &Pool, sql: &'static str) -> Result<()> {
    match pool {
        #[cfg(feature = "postgres")]
        Pool::Postgres(p, _) => {
            sqlx::query(sql).execute(p).await?;
        }
        #[cfg(feature = "mysql")]
        Pool::MySql(p, _) => {
            sqlx::query(sql).execute(p).await?;
        }
        #[cfg(feature = "sqlite")]
        Pool::Sqlite(_, _) => return Err(Error::Internal),
    }
    Ok(())
}

pub(in crate::data::migration) async fn interrupt_module(
    pool: &Pool,
    current: &super::Migrations,
) -> Result<()> {
    let plan = Plan::compile(current.ready()?, pool.dialect())?;
    interrupt(pool, &plan).await
}

async fn interrupt(pool: &Pool, plan: &Plan) -> Result<()> {
    let next = &plan.batches[1];
    let ddl = &next.steps[0].sql;
    match pool {
        #[cfg(feature = "postgres")]
        Pool::Postgres(p, _) => {
            let mut tx = p.begin().await?;
            sqlx::query(AssertSqlSafe(ddl.as_str()))
                .execute(&mut *tx)
                .await?;
            // No completion record and no commit, as on connection loss.
            tx.rollback().await?;
        }
        #[cfg(feature = "mysql")]
        Pool::MySql(p, _) => {
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            // Leave durable intent and the first committed DDL, but no
            // progress update. Recovery uses a different physical session.
            sqlx::query(
                "INSERT INTO nuages_migrations
                (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum)
                SELECT 2,?,?,'applying',0,catalog_checksum FROM nuages_migrations WHERE id=1",
            )
            .bind(&next.checksum)
            .bind(&next.ddl_checksum)
            .execute(&mut *conn)
            .await?;
            sqlx::query(AssertSqlSafe(ddl.as_str()))
                .execute(&mut *conn)
                .await?;
        }
        #[cfg(feature = "sqlite")]
        Pool::Sqlite(_, _) => return Err(Error::Internal),
    }
    Ok(())
}

// Interrupt after the first compact DDL commits and before its journal
// row advances. A replacement must be resumable by its original first ID.
#[cfg(feature = "mysql")]
pub(in crate::data::migration) async fn interrupt_squash(
    pool: &sqlx::MySqlPool,
    current: &super::Migrations,
) -> Result<()> {
    let mut conn = pool.acquire().await?;
    conn.close_on_drop();
    let history = current.squashed().ready()?.for_mysql(&mut conn).await?;
    let plan = Plan::compile(history, Dialect::MySql)?;
    let batch = &plan.batches[0];
    sqlx::query(AssertSqlSafe(plan.history_ddl()))
        .execute(&mut *conn)
        .await?;
    let catalog = super::mysql::catalog(&mut conn, &plan).await?;
    let before = catalog.hash()?;
    sqlx::query(
        "INSERT INTO nuages_migrations
         (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum)
         VALUES (?,?,?,'applying',0,?)",
    )
    .bind(batch.id)
    .bind(&batch.checksum)
    .bind(&batch.ddl_checksum)
    .bind(&before)
    .execute(&mut *conn)
    .await?;
    super::mysql::execute_step(&mut conn, &batch.steps[0], &catalog, &before, batch.id, 0).await
}

pub(in crate::data::migration) async fn interrupt_identity(
    pool: &Pool,
    current: &super::Migrations,
    _after_keys: bool,
) -> Result<()> {
    let plan = Plan::compile(current.ready()?, pool.dialect())?;
    let batch = plan.batches.last().unwrap();
    match pool {
        #[cfg(feature = "postgres")]
        Pool::Postgres(p, _) => {
            let mut tx = p.begin().await?;
            for step in &batch.steps {
                sqlx::query(AssertSqlSafe(step.sql.as_str()))
                    .execute(&mut *tx)
                    .await?;
            }
            tx.rollback().await?;
        }
        #[cfg(feature = "mysql")]
        Pool::MySql(p, _) => {
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            let catalog = super::mysql::catalog(&mut conn, &plan).await?;
            let step = &batch.steps[0];
            let (before, moved) =
                super::mysql::identity::checkpoint(&mut conn, step, &catalog).await?;
            assert!(!moved);
            sqlx::query(
                "INSERT INTO nuages_migrations
                (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum)
                VALUES (?,?,?,'applying',0,?)",
            )
            .bind(batch.id)
            .bind(&batch.checksum)
            .bind(&batch.ddl_checksum)
            .bind(&before)
            .execute(&mut *conn)
            .await?;
            // Simulate a disconnect after the implicit commit but before
            // advancing the journal. Status and apply reopen a new session.
            super::mysql::execute_step(&mut conn, step, &catalog, &before, batch.id, 0).await?;
            if _after_keys {
                let current = super::mysql::catalog(&mut conn, &plan).await?;
                assert_eq!(
                    super::mysql::identity::checkpoint(&mut conn, step, &current).await?,
                    (before, true)
                );
                super::mysql::record_progress(&mut conn, batch, 1, &current).await?;
                let step = &batch.steps[1];
                let (proof, changed) =
                    super::mysql::identity::checkpoint(&mut conn, step, &current).await?;
                assert!(!changed);
                super::mysql::execute_step(&mut conn, step, &current, &proof, batch.id, 1).await?;
            }
        }
        #[cfg(feature = "sqlite")]
        Pool::Sqlite(_, _) => return Err(Error::Internal),
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL or MySQL database via ./db verify"]
async fn isolated_migrations() -> Result<()> {
    let database = isolated("DATABASE_URL")?;
    match env::var("NUAGES_TEST_MIGRATIONS").as_deref() {
        Ok("all") | Err(env::VarError::NotPresent) => {
            phase(|| install_race_interrupt_resume_and_detect_drift(database)).await
        }
        Ok(group) => phase(|| focused(database, group)).await,
        Err(_) => Err(Error::Invalid("migration test group")),
    }
}

// Reuse the product scenarios on a short history. Keep the complete chain
// for cross-feature changes: install races and final drift need the same DB.
async fn focused(database: Database, group: &str) -> Result<()> {
    use super::super::{Migrations, backfill, checks, foreign_tests, key_tests};
    let root = tempdir()?;
    let pool = database.connect(root.path(), 3, Open::Apply).await?;
    let directory = root.path().join("migrations");
    let migrations = Migrations::new(&directory);
    let base = || App::new("Migration").database(database.clone());
    match group {
        "baseline" => {
            let reference = isolated("NUAGES_TEST_BASELINE_REFERENCE_URL")?;
            if reference.backfill_target(root.path())? == database.backfill_target(root.path())? {
                return Err(Error::Invalid("expected two disposable databases"));
            }
            phase(|| {
                super::super::baseline::tests::exercise(&pool, &base, root.path(), Some(&reference))
            })
            .await?
        }
        "merge" => {
            phase(|| super::super::merge::tests::ordered::exercise(&pool, root.path())).await?
        }
        "inspect" => {
            phase(|| super::super::catalog::tests::exercise(&pool, &base, root.path())).await?
        }
        "squash" | "squash-legacy" => {
            phase(|| {
                super::super::squash::tests::exercise(&pool, &base, root.path(), group == "squash")
            })
            .await?
        }
        "graph" => {
            phase(|| super::super::graph::tests::exercise(&pool, &base, root.path())).await?
        }
        "graph-squash" => {
            phase(|| super::super::graph::tests::exercise_squashed(&pool, &base, root.path()))
                .await?
        }
        "targets" => {
            phase(|| super::super::target::tests::exercise(&pool, &base, root.path())).await?
        }
        "modules" => phase(|| super::super::module_tests::exercise(&pool, &directory)).await?,
        "keys" => {
            let indexed = phase(|| key_tests::exercise(&pool, &migrations)).await?;
            let latest = phase(|| key_tests::uuid::exercise(&pool, &indexed)).await?;
            phase(|| key_tests::conditional::exercise(&pool, &latest)).await?;
        }
        "foreign" => {
            let current = phase(|| foreign_tests::exercise(&pool, &migrations)).await?;
            phase(|| super::super::account::tests::exercise(&pool, current)).await?;
        }
        "checks" => {
            phase(|| checks::tests::exercise(&pool, &migrations)).await?;
        }
        "backfill" => phase(|| backfill::tests::exercise(&pool, &base, root.path())).await?,
        "columns" => phase(|| column_changes(&pool, &base, root.path())).await?,
        "data" => phase(|| super::super::data_step_tests::exercise(&pool, &directory)).await?,
        "identity" => phase(|| super::super::identity_tests::exercise(&pool, &directory)).await?,
        // Each mode runs via ./db test on its own fresh server database.
        "rename-replay" | "rename-direct" => {
            phase(|| upgrade_tests::rename::fresh(&pool, &directory, group == "rename-replay"))
                .await?
        }
        _ => return Err(Error::Invalid("migration test group")),
    }
    pool.close().await;
    Ok(())
}

async fn column_changes(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &std::path::Path,
) -> Result<()> {
    use super::super::{check_tests, default_tests, units};
    default_tests::exercise(pool, base, root).await?;
    let base = || default_tests::register(base());
    check_tests::exercise(pool, &base, root).await?;
    let base = || check_tests::register(base());
    units::tests::size::exercise(pool, &base, root).await?;
    let base = || units::tests::size::register(base());
    units::tests::exercise(pool, &base, root).await?;
    let base = || units::tests::register(base());
    upgrade_tests::rename::exercise(pool, &base, root).await?;
    let base = || upgrade_tests::rename::register(base());
    upgrade_tests::rename::constrained::exercise(pool, &base, root).await?;
    let base = || upgrade_tests::rename::constrained::register(base());
    super::super::removal::tests::exercise(pool, &base, root).await?;
    #[cfg(feature = "mysql")]
    if let Pool::MySql(db, _) = pool {
        let base = || super::super::removal::tests::register(base());
        created::exercise(db, &base, root).await?;
    }
    #[cfg(feature = "postgres")]
    if let Pool::Postgres(pg, _) = pool {
        compacted_columns(pg).await?;
    }
    Ok(())
}

// Logical restores recreate only live columns. A name, order or constraint
// change must still be detected after a DROP before the identity column.
#[cfg(feature = "postgres")]
async fn compacted_columns(pg: &sqlx::PgPool) -> Result<()> {
    use super::super::{Migrations, Upgrade};

    #[derive(Model)]
    #[model(name = "sample.Item", table = "short_item")]
    struct Old {
        legacy: i64,
        id: Key<Self>,
        balance: i64,
    }

    #[derive(Model)]
    #[model(name = "sample.Item", table = "short_item")]
    struct Current {
        id: Key<Self>,
        balance: i64,
    }

    let dir = tempdir()?;
    let base = Migrations::new(dir.path().join("upgraded"));
    base.clone().model::<Old>().make()?;
    let app = base.model::<Current>();
    app.make_with(&[Upgrade::drop_column::<Current>("legacy")])?;
    let direct = Migrations::new(dir.path().join("new")).model::<Current>();
    direct.make()?;
    let fresh = Plan::compile(direct.ready()?, Dialect::Postgres)?;

    let mut tx = pg.begin().await?;
    sqlx::raw_sql("CREATE SCHEMA compacted; SET LOCAL search_path TO compacted")
        .execute(&mut *tx)
        .await?;
    app.apply_pg(&mut tx).await?;
    sqlx::query("DROP TABLE short_item")
        .execute(&mut *tx)
        .await?;
    for step in &fresh.batches[0].steps {
        sqlx::query(AssertSqlSafe(step.sql.as_str()))
            .execute(&mut *tx)
            .await?;
    }
    app.check_pg(&mut tx).await?;
    sqlx::query("ALTER TABLE short_item ALTER COLUMN balance DROP NOT NULL")
        .execute(&mut *tx)
        .await?;
    assert!(matches!(app.check_pg(&mut tx).await, Err(Error::Schema(_))));
    tx.rollback().await?;
    Ok(())
}

async fn install_race_interrupt_resume_and_detect_drift(database: Database) -> Result<()> {
    let root = tempdir()?;
    let migrations = root.path().join("migrations");
    std::fs::create_dir(&migrations)?;
    legacy(&migrations)?;
    let project = App::new("P1")
        .database(database.clone())
        .model::<Tag>()
        .project(root.path())?;
    let pool = database.connect(root.path(), 3, Open::Apply).await?;
    let first = project.migrations();
    let (a, b) = tokio::join!(pool.migrate(first, "apply"), pool.migrate(first, "apply"));
    let mut results = [a?, b?];
    results.sort();
    assert!(results[0].contains("0 migration") && results[1].contains("1 migration"));
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let row = tx.insert::<Tag>(vec![Tag::NAME.set("Café".into())]).await?;
    let later = tx.insert::<Tag>(vec![Tag::NAME.set("café".into())]).await?;
    let highest = tx
        .insert::<Tag>(vec![Tag::NAME.set("Café ".into())])
        .await?;
    let tags = QuerySet::new(Filter::all());
    tx.delete(&tags, later.id, None).await?;
    tx.delete(&tags, highest.id, None).await?;
    tx.commit().await?;
    app.close().await;
    let next = App::new("P1")
        .database(database.clone())
        .model::<Extended>()
        .project(root.path())?;
    next.migrations().make()?;
    let plan = Plan::compile(next.migrations().ready()?, database.dialect())?;
    interrupt(&pool, &plan).await?;
    assert!(pool.migrate(next.migrations(), "check").await.is_err());
    let status = pool.migrate(next.migrations(), "status").await?;
    if database.dialect() == Dialect::MySql {
        assert!(status.contains("applying") && status.contains("observed=1/2"));
    } else {
        assert!(status.contains("pending"));
    }
    let (a, b) = tokio::join!(
        pool.migrate(next.migrations(), "apply"),
        pool.migrate(next.migrations(), "apply")
    );
    a?;
    b?;
    let base = || {
        composite::register(
            App::new("P2")
                .database(database.clone())
                .model::<Extended>()
                .model::<Link>(),
        )
    };
    super::super::backfill::tests::exercise(&pool, &base, root.path()).await?;
    let base = || super::super::backfill::tests::register(base());
    column_changes(&pool, &base, root.path()).await?;
    let base = || super::super::default_tests::register(base());
    let base = || super::super::check_tests::register(base());
    let base = || super::super::units::tests::size::register(base());
    let base = || super::super::units::tests::register(base());
    let base = || upgrade_tests::rename::register(base());
    let base = || upgrade_tests::rename::constrained::register(base());
    let base = || super::super::removal::tests::register(base());
    #[cfg(feature = "mysql")]
    let base = || {
        if pool.dialect() == Dialect::MySql {
            created::register(base())
        } else {
            base()
        }
    };
    let base = || crate::data::identity::tests::register(base());
    let installed = upgrade_tests::original(base()).project(root.path())?;
    installed.migrations().make()?;
    installed.migration_command("apply").await?;
    composite::exercise(&pool, installed.migrations()).await?;
    crate::data::identity::tests::exercise(&installed).await?;
    let app = installed.start().await?;
    let mut tx = app.transaction().await?;
    let tags = QuerySet::<Extended>::new(Filter::all());
    let preserved = tx.one(&tags).await?;
    assert_eq!(preserved.id.get(), row.id.get());
    assert_eq!(preserved.name, row.name);
    assert!(preserved.slug.is_none() && preserved.note.is_none());
    let fresh = tx
        .insert::<Extended>(vec![Extended::NAME.set("new".into())])
        .await?;
    assert!(fresh.id.get() > highest.id.get());
    tx.update(
        &tags,
        preserved.id,
        None,
        vec![Extended::SLUG.set(Some("stored".into()))],
    )
    .await?;
    tx.insert::<Link>(vec![Link::TAG.set(Ref::new(preserved.id))])
        .await?;
    tx.commit().await?;
    app.close().await;
    assert!(matches!(
        raw(&pool, "INSERT INTO catalog_link(tag_id) VALUES (-1)").await,
        Err(Error::Constraint)
    ));
    assert!(matches!(
        raw(&pool, "INSERT INTO catalog_tag(name) VALUES ('Café')").await,
        Err(Error::Duplicate)
    ));
    installed.migration_command("apply").await?;
    let app = installed.start().await?;
    let mut tx = app.transaction().await?;
    assert_eq!(
        tx.get(&tags, preserved.id).await?.slug.as_deref(),
        Some("stored")
    );
    tx.commit().await?;
    app.close().await;
    let ids = upgrade_tests::seed(&pool).await?;
    let installed = upgrade_tests::upgraded(base()).project(root.path())?;
    upgrade_tests::author(installed.migrations())?;
    interrupt_transform(&pool, installed.migrations(), Stage::Purchase).await?;
    upgrade_tests::verify(&pool, &installed, ids).await?;
    let installed = upgrade_tests::expanded(base()).project(root.path())?;
    let high = upgrade_tests::expand(&pool, installed.migrations()).await?;
    interrupt_transform(&pool, installed.migrations(), Stage::Organization).await?;
    upgrade_tests::verify_expanded(&pool, &installed, high).await?;
    let expanded = || upgrade_tests::expanded(base());
    let source = upgrade_tests::copy::initial(expanded()).project(root.path())?;
    let high = upgrade_tests::copy::seed(&pool, &source).await?;
    let installed = upgrade_tests::copy::copied(expanded()).project(root.path())?;
    upgrade_tests::copy::author(installed.migrations())?;
    interrupt_transform(&pool, installed.migrations(), Stage::Copy).await?;
    upgrade_tests::copy::verify(&pool, &installed, high).await?;
    #[cfg(feature = "postgres")]
    #[allow(irrefutable_let_patterns)]
    if let Pool::Postgres(pg, _) = &pool {
        restored_module_checks(pg).await?;
    }
    let current = super::super::key_tests::exercise(&pool, installed.migrations()).await?;
    let current = super::super::foreign_tests::exercise(&pool, &current).await?;
    let current = super::super::key_tests::uuid::exercise(&pool, &current).await?;
    let current = super::super::uuid_tests::edits::exercise(&pool, &current).await?;
    let current = super::super::checks::tests::exercise(&pool, &current).await?;
    let current = super::super::account::tests::exercise(&pool, current).await?;
    raw(
        &pool,
        "ALTER TABLE catalog_tag ADD COLUMN unexpected BIGINT",
    )
    .await?;
    for command in ["status", "plan", "check", "apply"] {
        assert!(matches!(
            pool.migrate(&current, command).await,
            Err(Error::Schema(_))
        ));
    }
    pool.close().await;
    Ok(())
}

#[cfg(feature = "postgres")]
async fn restored_module_checks(pg: &sqlx::PgPool) -> Result<()> {
    use sqlx::Acquire;

    // Use the existing disposable DB, with its own history for this schema.
    let mut db = pg.begin().await?;
    sqlx::raw_sql("CREATE SCHEMA media_restore; SET LOCAL search_path TO media_restore;")
        .execute(&mut *db)
        .await?;
    let dir = tempdir()?;
    let migrations = super::Migrations::new(dir.path())
        .module("media", include_str!("../../../media/schema.sql"))
        .module("tasks", crate::tasks::SCHEMA)
        .module(
            "attachments",
            include_str!("../../../attachments/schema.sql"),
        );
    migrations.make()?;
    migrations.apply_pg(&mut db).await?;
    let installed = migrations.status_pg(&mut db).await?;

    // Like pg_dump, feed PostgreSQL its own rendered definitions. In PG 17
    // this can move the array cast onto its elements on the second parse.
    let checks: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT c.conrelid::regclass::text, quote_ident(c.conname),
                pg_get_constraintdef(c.oid), pg_get_expr(c.conbin,c.conrelid)
           FROM pg_constraint c JOIN pg_attribute a
             ON a.attrelid=c.conrelid AND c.conkey=ARRAY[a.attnum]
          WHERE c.contype='c'
            AND ((c.conrelid IN ('nuages_media'::regclass,'nuages_task'::regclass,'nuages_attachment'::regclass) AND a.attname='status')
              OR (c.conrelid='nuages_variant'::regclass AND a.attname IN ('role','mime')))",
    )
    .fetch_all(&mut *db)
    .await?;
    assert_eq!(checks.len(), 5);
    for (table, name, definition, _) in &checks {
        sqlx::query(AssertSqlSafe(format!(
            "ALTER TABLE {table} DROP CONSTRAINT {name}, ADD CONSTRAINT {name} {definition}"
        )))
        .execute(&mut *db)
        .await?;
    }
    migrations.check_pg(&mut db).await?;
    assert_eq!(migrations.status_pg(&mut db).await?, installed);

    let insert = "INSERT INTO nuages_media(id,status,expires_at)
                  VALUES ('sample','archived',0) RETURNING status";
    let mut probe = db.begin().await?;
    assert!(matches!(
        sqlx::query(insert)
            .execute(&mut *probe)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    probe.rollback().await?;

    let (_, name, _, expression) = checks.iter().find(|row| row.0 == "nuages_media").unwrap();
    sqlx::query(AssertSqlSafe(format!(
        "ALTER TABLE nuages_media DROP CONSTRAINT {name}"
    )))
    .execute(&mut *db)
    .await?;
    assert!(matches!(
        migrations.check_pg(&mut db).await,
        Err(Error::Schema(_))
    ));
    sqlx::query(AssertSqlSafe(format!(
        "ALTER TABLE nuages_media ADD CONSTRAINT {name} CHECK (({expression}) OR status='archived')"
    )))
    .execute(&mut *db)
    .await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>(insert)
            .fetch_one(&mut *db)
            .await?,
        "archived"
    );
    assert!(matches!(
        migrations.check_pg(&mut db).await,
        Err(Error::Schema(_))
    ));
    assert!(matches!(
        migrations.status_pg(&mut db).await,
        Err(Error::Schema(_))
    ));
    db.rollback().await?;
    Ok(())
}

#[cfg(feature = "mysql")]
#[test]
fn mysql_rejects_a_composite_key_whose_total_exceeds_the_index_limit() -> Result<()> {
    #[derive(Model)]
    #[model(name = "test.Large", table = "large_key", unique(group_id, code))]
    struct Large {
        id: Key<Large>,
        group_id: i64,
        #[column(max_len = 767)]
        code: String,
    }
    let dir = tempdir()?;
    let m = super::Migrations::new(dir.path()).model::<Large>();
    m.make()?;
    assert!(matches!(
        Plan::compile(m.ready()?, Dialect::MySql),
        Err(Error::Schema(_))
    ));
    Ok(())
}

#[cfg(feature = "mysql")]
#[test]
fn mysql_key_budget_accounts_for_encoded_and_native_decimal_widths() -> Result<()> {
    #[derive(Model)]
    #[model(name = "test.Price", table = "price_budget", index(code, amount))]
    struct Price {
        id: Key<Self>,
        #[column(max_len = 729)]
        code: String,
        amount: crate::WideDecimal<38, 12>,
    }
    let root = tempdir()?;
    let mut schema = super::Migrations::new(root.path())
        .model::<Price>()
        .schema()?;
    let table = schema.models.get_mut("test.Price").unwrap();
    for (native, kind, limit) in [
        // 39 four-byte characters in a utf8mb4 column.
        (false, Price::AMOUNT.field().kind, 729),
        // DECIMAL(38,12) occupies 12 + 6 bytes. DECIMAL(18,3) needs 7 + 2.
        (true, Price::AMOUNT.field().kind, 763),
        (
            true,
            crate::data::Kind::Decimal {
                precision: 18,
                scale: 3,
            },
            765,
        ),
    ] {
        let amount = table
            .columns
            .iter_mut()
            .find(|c| c.name == "amount")
            .unwrap();
        amount.native = native;
        amount.kind = kind;
        for width in [limit, limit + 1] {
            table
                .columns
                .iter_mut()
                .find(|c| c.name == "code")
                .unwrap()
                .max_len = Some(width);
            assert_eq!(
                super::plan::validate_mysql_keys(table).is_ok(),
                width == limit
            );
        }
    }
    Ok(())
}

enum Stage {
    Defaults,
    Units,
    Rename,
    Purchase,
    Organization,
    Copy,
    Foreign,
    Uuid,
    Nullability,
}

pub(in crate::data::migration) async fn interrupt_rename(
    pool: &Pool,
    migrations: &super::Migrations,
) -> Result<()> {
    interrupt_transform(pool, migrations, Stage::Rename).await
}

pub(in crate::data::migration) async fn interrupt_nullability(
    pool: &Pool,
    migrations: &super::Migrations,
) -> Result<()> {
    interrupt_transform(pool, migrations, Stage::Nullability).await
}

pub(in crate::data::migration) async fn interrupt_units(
    pool: &Pool,
    migrations: &super::Migrations,
) -> Result<()> {
    interrupt_transform(pool, migrations, Stage::Units).await
}

pub(in crate::data::migration) async fn interrupt_defaults(
    pool: &Pool,
    migrations: &super::Migrations,
) -> Result<()> {
    interrupt_transform(pool, migrations, Stage::Defaults).await
}

pub(in crate::data::migration) async fn interrupt_uuid_edit(
    pool: &Pool,
    migrations: &super::Migrations,
) -> Result<()> {
    interrupt_transform(pool, migrations, Stage::Uuid).await
}

pub(in crate::data::migration) async fn interrupt_foreign(
    pool: &Pool,
    migrations: &super::Migrations,
) -> Result<()> {
    interrupt_transform(pool, migrations, Stage::Foreign).await
}

async fn interrupt_transform(
    pool: &Pool,
    migrations: &super::Migrations,
    stage: Stage,
) -> Result<()> {
    let plan = Plan::compile(migrations.ready()?, pool.dialect())?;
    let batch = plan.batches.last().unwrap();
    match pool {
        #[cfg(feature = "postgres")]
        Pool::Postgres(p, _) => {
            let mut tx = p.begin().await?;
            for step in &batch.steps {
                if let Some((update, _)) = step.row_copy(Dialect::Postgres) {
                    sqlx::query(AssertSqlSafe(update)).execute(&mut *tx).await?;
                }
                if let Some((update, _, value)) = step.backfill(Dialect::Postgres) {
                    sqlx::query(AssertSqlSafe(update))
                        .bind(value.as_ref())
                        .execute(&mut *tx)
                        .await?;
                }
                sqlx::query(AssertSqlSafe(step.sql.as_str()))
                    .execute(&mut *tx)
                    .await?;
            }
            tx.rollback().await?;
            if matches!(stage, Stage::Copy) {
                let count: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM information_schema.columns
                    WHERE table_schema=current_schema() AND table_name='upgrade_total'
                    AND column_name IN ('amount_copy','amount_text')",
                )
                .fetch_one(p)
                .await?;
                assert_eq!(count, 0);
            }
            sqlx::query(match stage {
                Stage::Purchase => "SELECT old_reference FROM upgrade_purchase",
                Stage::Organization => "SELECT old_limit, old_rank FROM upgrade_org",
                Stage::Copy => "SELECT amount FROM upgrade_total",
                Stage::Nullability
                | Stage::Uuid
                | Stage::Defaults
                | Stage::Units
                | Stage::Rename => {
                    // The previous catalog and journal must still agree.
                    assert!(
                        pool.migrate(migrations, "status")
                            .await?
                            .contains("pending")
                    );
                    return Ok(());
                }
                Stage::Foreign => {
                    if let Some(link) = batch.steps[0].added_reference() {
                        let history = migrations.ready()?;
                        let before = &history.entries.last().unwrap().0.before;
                        let field = before.table(&link.table).unwrap().column(&link.column)?;
                        if let Some(previous) = &field.target {
                            // A rolled-back replacement must still point solely at
                            // the original parent, including for composite FKs.
                            let parents: Vec<String> = sqlx::query_scalar(
                                "SELECT t.relname::text FROM pg_constraint c
                                 JOIN pg_class t ON t.oid=c.confrelid
                                 JOIN pg_attribute a ON a.attrelid=c.conrelid AND a.attnum=ANY(c.conkey)
                                 WHERE c.contype='f' AND c.conrelid=to_regclass($1) AND a.attname=$2",
                            )
                            .bind(&link.table)
                            .bind(&link.column)
                            .fetch_all(p)
                            .await?;
                            assert_eq!(parents, [previous.as_str()]);
                            return Ok(());
                        }
                    }
                    if let super::Target::Foreign { link, .. } = &batch.steps[0].target
                        && link.scope.is_some()
                    {
                        let present: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT 1 FROM pg_constraint
                             WHERE contype='f' AND conrelid=to_regclass($1)
                             AND confrelid=to_regclass($2) AND array_length(conkey,1)=2)",
                        )
                        .bind(&link.table)
                        .bind(&link.parent)
                        .fetch_one(p)
                        .await?;
                        assert_eq!(present, !link.adding);
                        return Ok(());
                    }
                    // The rolled-back ALTER must not have changed the constraint.
                    if batch.steps[0].added_reference().is_some() {
                        raw(pool, "UPDATE fk_event SET venue_id=987654 WHERE slot=2").await?;
                        raw(pool, "UPDATE fk_event SET venue_id=NULL WHERE slot=2").await?;
                    } else {
                        let deleting = if batch.steps[0].table == "fk_pass" {
                            "DELETE FROM fk_event WHERE slot=1"
                        } else {
                            "DELETE FROM fk_venue"
                        };
                        assert!(matches!(raw(pool, deleting).await, Err(Error::Constraint)));
                    }
                    return Ok(());
                }
            })
            .fetch_one(p)
            .await?;
        }
        #[cfg(feature = "mysql")]
        Pool::MySql(p, _) => {
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            let current = super::mysql::catalog(&mut conn, &plan).await?;
            let before = current.hash()?;
            sqlx::query(
                "INSERT INTO nuages_migrations
                (id,checksum,ddl_checksum,status,completed_steps,catalog_checksum)
                VALUES (?,?,?,'applying',0,?)",
            )
            .bind(batch.id)
            .bind(&batch.checksum)
            .bind(&batch.ddl_checksum)
            .bind(&before)
            .execute(&mut *conn)
            .await?;
            super::mysql::execute_step(&mut conn, &batch.steps[0], &current, &before, batch.id, 0)
                .await?;
            drop(conn);
            assert!(
                pool.migrate(migrations, "status")
                    .await?
                    .contains("observed=1/")
            );

            if matches!(stage, Stage::Copy) {
                return interrupt_copy(pool, migrations, &plan, batch).await;
            }
            if matches!(stage, Stage::Nullability) {
                // A late legacy writer will exercise the remaining probes
                // before the real runner resumes this interrupted batch.
                return Ok(());
            }
            if matches!(batch.steps[0].target, super::Target::Foreign { .. }) {
                // A constraint with the right name but another rule must not
                // be accepted as a successful, unrecorded DDL completion.
                if let super::Target::Foreign { name, link, .. } = &batch.steps[0].target
                    && link.adding
                {
                    for (action, valid) in [("CASCADE", false), ("RESTRICT", true)] {
                        use super::super::schema::ident;
                        let table = ident(&link.table);
                        let name = ident(name);
                        let drop = format!("ALTER TABLE {table} DROP FOREIGN KEY {name}");
                        let mut source = ident(&link.column);
                        let mut target = "id".to_owned();
                        if let Some((local, remote)) = &link.scope {
                            source = format!("{}, {source}", ident(local));
                            target = format!("{}, id", ident(remote));
                        }
                        let add = format!(
                            "ALTER TABLE {table} ADD CONSTRAINT {name} FOREIGN KEY ({source}) REFERENCES {} ({target}) ON DELETE {action}",
                            ident(&link.parent)
                        );
                        sqlx::query(AssertSqlSafe(drop)).execute(p).await?;
                        if link.scope.is_some() {
                            assert!(pool.migrate(migrations, "status").await.is_err());
                        }
                        sqlx::query(AssertSqlSafe(add)).execute(p).await?;
                        assert_eq!(pool.migrate(migrations, "status").await.is_ok(), valid);
                    }
                }
                // Exercise normal resume after ADD for the unscoped FK.
                // The composite case also loses the acknowledgment of DROP.
                if batch.steps[0]
                    .added_reference()
                    .is_none_or(|link| link.scope.is_none())
                {
                    return Ok(());
                }
            }

            if matches!(stage, Stage::Rename)
                && let super::Target::Transform { column, .. } = &batch.steps[0].target
                && matches!(column.kind, crate::data::Kind::WideDecimal { .. })
                && !column.native
                && batch.steps[0].table == "literal_quote"
            {
                let table = &migrations.ready()?.latest.models["literal.Quote"];
                let name = super::plan::constraint(&table.name, &column.name);
                let (_, original) = super::plan::definition(Dialect::MySql, table, column)?;
                let original = original.unwrap();
                let weaker = original.replace("[01]", "[012]");
                assert_ne!(original, weaker);
                for (check, valid) in [(weaker, false), (original, true)] {
                    let sql = format!("ALTER TABLE literal_quote DROP CHECK {name}, ADD {check}");
                    sqlx::query(AssertSqlSafe(sql)).execute(p).await?;
                    assert_eq!(pool.migrate(migrations, "status").await.is_ok(), valid);
                }
            }
            if matches!(stage, Stage::Units)
                && let super::Target::Transform { column, .. } = &batch.steps[0].target
                && matches!(column.kind, crate::data::Kind::Decimal { .. })
            {
                // A completed ADD with a valid marker but a weakened CHECK
                // cannot be accepted by a reader after a disconnect.
                let schema = migrations.ready()?.latest;
                let table = &schema.models["units.Slot"];
                let name = super::plan::constraint(&table.name, &column.name);
                let (_, original) = super::plan::definition(Dialect::MySql, table, column)?;
                let wrong = format!("CONSTRAINT {name} CHECK (amount BETWEEN -99999 AND 100000)");
                for (check, valid) in [(wrong, false), (original.unwrap(), true)] {
                    let sql = format!("ALTER TABLE unit_slot DROP CHECK {name}, ADD {check}");
                    sqlx::query(AssertSqlSafe(sql)).execute(p).await?;
                    assert_eq!(pool.migrate(migrations, "status").await.is_ok(), valid);
                }
            }
            if matches!(
                stage,
                Stage::Organization
                    | Stage::Uuid
                    | Stage::Defaults
                    | Stage::Units
                    | Stage::Rename
                    | Stage::Foreign
            ) {
                // Lose the connection at each DDL boundary. Each fresh reader
                // must recognize exactly one step beyond the durable journal.
                for (i, step) in batch.steps.iter().enumerate().skip(1) {
                    let mut conn = p.acquire().await?;
                    conn.close_on_drop();
                    let current = super::mysql::catalog(&mut conn, &plan).await?;
                    super::mysql::advance(&mut conn, batch.id, i, false, &current).await?;
                    super::mysql::execute_step(
                        &mut conn,
                        step,
                        &current,
                        &current.hash()?,
                        batch.id,
                        i,
                    )
                    .await?;
                    drop(conn);
                    if matches!(stage, Stage::Defaults)
                        && let super::Target::Transform { edit, .. } = &step.target
                        && edit.destination() == "label"
                    {
                        // A different expression with the same column and
                        // operation marker must stop recovery.
                        raw(pool, "ALTER TABLE literal_plan ALTER COLUMN label SET DEFAULT (CONVERT(X'41' USING utf8mb4))").await?;
                        assert!(matches!(
                            pool.migrate(migrations, "status").await,
                            Err(Error::Schema(_))
                        ));
                        raw(pool, "ALTER TABLE literal_plan ALTER COLUMN label SET DEFAULT (CONVERT(X'' USING utf8mb4))").await?;
                    }
                    if let super::Target::Transform { edit, .. } = &step.target
                        && edit.destination() == "units_text"
                    {
                        // The UUID of the exact divergent row must survive
                        // disconnect between the ALTER and its journal entry.
                        let id: String =
                            sqlx::query_scalar("SELECT id FROM ue_line WHERE units=-7")
                                .fetch_one(p)
                                .await?;
                        raw(pool, "UPDATE ue_line SET units_text='-07' WHERE units=-7").await?;
                        let Err(Error::Schema(message)) = pool.migrate(migrations, "apply").await
                        else {
                            panic!("expected a row copy mismatch");
                        };
                        assert!(message.contains(&id), "{message}");
                        raw(pool, "UPDATE ue_line SET units_text='-7' WHERE units=-7").await?;
                    }
                    if let super::Target::Transform { edit, .. } = &step.target
                        && edit.destination() == "verified"
                    {
                        // A constraint with the right name but a weaker
                        // expression must not be certified after a disconnect.
                        let name = super::plan::constraint("upgrade_org", "verified");
                        for (allowed, valid) in [("0,1,2", false), ("0,1", true)] {
                            sqlx::query(AssertSqlSafe(format!(
                                "ALTER TABLE upgrade_org DROP CHECK {name}, ADD CONSTRAINT {name} CHECK (verified IN ({allowed}))"
                            ))).execute(p).await?;
                            assert_eq!(pool.migrate(migrations, "status").await.is_ok(), valid);
                        }
                        raw(pool, "UPDATE upgrade_org SET verified=0").await?;
                        assert!(matches!(
                            pool.migrate(migrations, "apply").await,
                            Err(Error::Schema(_))
                        ));
                        raw(pool, "UPDATE upgrade_org SET verified=1").await?;
                    }
                    let status = pool.migrate(migrations, "status").await?;
                    assert!(status.contains(&format!("recorded={i}, observed={}/", i + 1)));
                }
                assert!(pool.migrate(migrations, "check").await.is_err());
                return Ok(());
            }

            // Interrupt again after adding the nullable column. A different
            // writer's non-null value must survive an attempted resume.
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            let current = super::mysql::catalog(&mut conn, &plan).await?;
            super::mysql::advance(&mut conn, batch.id, 1, false, &current).await?;
            super::mysql::execute_step(
                &mut conn,
                &batch.steps[1],
                &current,
                &current.hash()?,
                batch.id,
                1,
            )
            .await?;
            drop(conn);
            raw(pool, "UPDATE upgrade_purchase SET currency='USD'").await?;
            assert!(matches!(
                pool.migrate(migrations, "apply").await,
                Err(Error::Schema(_))
            ));
            let saved: String = sqlx::query_scalar("SELECT currency FROM upgrade_purchase")
                .fetch_one(p)
                .await?;
            assert_eq!(saved, "USD");
            raw(pool, "UPDATE upgrade_purchase SET currency=NULL").await?;

            // Simulate a disconnect between the durable UPDATE and ALTER.
            let final_step = &batch.steps[2];
            let (update, _, value) = final_step.backfill(Dialect::MySql).unwrap();
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            sqlx::query(AssertSqlSafe(update))
                .bind(value.as_ref())
                .execute(&mut *conn)
                .await?;
            drop(conn);
            assert!(
                pool.migrate(migrations, "status")
                    .await?
                    .contains("observed=2/3")
            );
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            let current = super::mysql::catalog(&mut conn, &plan).await?;
            super::mysql::execute_step(
                &mut conn,
                final_step,
                &current,
                &current.hash()?,
                batch.id,
                2,
            )
            .await?;
            drop(conn);
            // After ALTER committed but before completion was recorded,
            // recovery must check the values again before advancing.
            raw(pool, "UPDATE upgrade_purchase SET currency='USD'").await?;
            assert!(matches!(
                pool.migrate(migrations, "apply").await,
                Err(Error::Schema(_))
            ));
            raw(pool, "UPDATE upgrade_purchase SET currency='KRW'").await?;
            assert!(
                pool.migrate(migrations, "status")
                    .await?
                    .contains("observed=3/3")
            );
        }
        #[cfg(feature = "sqlite")]
        Pool::Sqlite(_, _) => return Err(Error::Internal),
    }
    assert!(pool.migrate(migrations, "check").await.is_err());
    Ok(())
}

pub(in crate::data::migration) async fn interrupt_keys(
    pool: &Pool,
    m: &super::Migrations,
    reverse: bool,
) -> Result<()> {
    if pool.dialect() == Dialect::Sqlite {
        return Ok(());
    }
    let plan = Plan::compile(m.ready()?, pool.dialect())?;
    let batch = plan.batches.last().unwrap();
    interrupt_key_step(pool, &plan, batch, reverse).await?;
    if pool.dialect() == Dialect::MySql {
        let report = pool.migration_status(m).await?;
        let status = report.to_string();
        let retry = report
            .entries
            .iter()
            .find_map(|entry| entry.recovery.as_ref())
            .unwrap();
        if reverse {
            assert_eq!(retry.plan, "migrations plan --reverse");
            assert_eq!(retry.resume, "migrations revert");
        } else {
            assert_eq!(retry.plan, format!("migrations plan --target {}", batch.id));
            assert_eq!(
                retry.resume,
                format!("migrations apply --target {}", batch.id)
            );
        }
        let total = batch.steps(reverse).len();
        assert!(status.contains(&format!("observed=1/{total}")), "{status}");
        assert!(
            pool.migrate(m, if reverse { "apply" } else { "revert" })
                .await
                .is_err()
        );
    }
    Ok(())
}

pub(in crate::data::migration) async fn interrupt_app_undo(
    pool: &Pool,
    selected: &super::Migrations,
) -> Result<()> {
    let rows: Vec<(i64, String)> =
        crate::db::query_as("SELECT id,checksum FROM nuages_migrations ORDER BY id")
            .fetch_all(pool)
            .await?;
    let next = rows.len();
    let plan = Plan::compile(selected.ready()?.installed(rows)?, pool.dialect())?;
    let batch = &plan.batches[next];
    assert!(batch.app.as_ref().is_some_and(|e| e.undo_of.is_some()));
    interrupt_key_step(pool, &plan, batch, false).await
}

async fn interrupt_key_step(
    pool: &Pool,
    plan: &Plan,
    batch: &super::plan::Batch,
    reverse: bool,
) -> Result<()> {
    #[cfg(not(feature = "mysql"))]
    let _ = plan;
    let first = &batch.steps(reverse)[0];
    match pool {
        #[cfg(feature = "sqlite")]
        Pool::Sqlite(_, _) => return Ok(()),
        #[cfg(feature = "postgres")]
        Pool::Postgres(pg, _) => {
            let mut tx = pg.begin().await?;
            sqlx::query(AssertSqlSafe(first.sql.as_str()))
                .execute(&mut *tx)
                .await?;
            tx.rollback().await?;
        }
        #[cfg(feature = "mysql")]
        Pool::MySql(p, _) => {
            let mut conn = p.acquire().await?;
            conn.close_on_drop();
            let current = super::mysql::catalog(&mut conn, plan).await?;
            super::mysql::key_journal::begin(&mut conn, batch, reverse, &current).await?;
            super::mysql::execute_step(&mut conn, first, &current, &current.hash()?, batch.id, 0)
                .await?;
            drop(conn);
        }
    }
    Ok(())
}

#[cfg(feature = "mysql")]
async fn interrupt_copy(
    pool: &Pool,
    migrations: &super::Migrations,
    plan: &Plan,
    batch: &super::plan::Batch,
) -> Result<()> {
    #[allow(irrefutable_let_patterns)]
    let Pool::MySql(p, _) = pool else {
        return Err(Error::Internal);
    };
    // Conflicting non-null targets must not be overwritten on resume.
    raw(
        pool,
        "UPDATE upgrade_total SET amount_copy=8 WHERE amount=0",
    )
    .await?;
    assert!(matches!(
        pool.migrate(migrations, "apply").await,
        Err(Error::Schema(_))
    ));
    let value: i64 = sqlx::query_scalar("SELECT amount_copy FROM upgrade_total WHERE amount=0")
        .fetch_one(p)
        .await?;
    assert_eq!(value, 8);
    let missing: i64 = sqlx::query_scalar(
        "SELECT CAST(COUNT(*) AS SIGNED) FROM upgrade_total WHERE amount_copy IS NULL",
    )
    .fetch_one(p)
    .await?;
    assert_eq!(missing, 2);
    raw(
        pool,
        "UPDATE upgrade_total SET amount_copy=NULL WHERE amount=0",
    )
    .await?;

    // Drop the connection after data commit but before NOT NULL. A source
    // changed in the meantime makes the committed copy stale.
    let mut conn = p.acquire().await?;
    conn.close_on_drop();
    let (update, _) = batch.steps[1].row_copy(Dialect::MySql).unwrap();
    sqlx::query(AssertSqlSafe(update))
        .execute(&mut *conn)
        .await?;
    drop(conn);
    raw(pool, "UPDATE upgrade_total SET amount=7 WHERE amount=0").await?;
    assert!(matches!(
        pool.migrate(migrations, "apply").await,
        Err(Error::Schema(_))
    ));
    raw(pool, "UPDATE upgrade_total SET amount=0 WHERE amount=7").await?;

    // Finish the DDL without the last progress record and corrupt a
    // previously recorded destination. Finalization must recheck both.
    let mut conn = p.acquire().await?;
    conn.close_on_drop();
    for (i, step) in batch.steps.iter().enumerate().skip(1) {
        let current = super::mysql::catalog(&mut conn, plan).await?;
        super::mysql::execute_step(&mut conn, step, &current, &current.hash()?, batch.id, i)
            .await?;
        if i + 1 < batch.steps.len() {
            let current = super::mysql::catalog(&mut conn, plan).await?;
            super::mysql::advance(&mut conn, batch.id, i + 1, false, &current).await?;
        }
    }
    drop(conn);
    raw(
        pool,
        "UPDATE upgrade_total SET amount_copy=9 WHERE amount=0",
    )
    .await?;
    assert!(matches!(
        pool.migrate(migrations, "apply").await,
        Err(Error::Schema(_))
    ));
    raw(
        pool,
        "UPDATE upgrade_total SET amount_copy=0 WHERE amount=0",
    )
    .await?;
    raw(
        pool,
        "UPDATE upgrade_total SET amount_text='00' WHERE amount=0",
    )
    .await?;
    assert!(matches!(
        pool.migrate(migrations, "apply").await,
        Err(Error::Schema(_))
    ));
    raw(
        pool,
        "UPDATE upgrade_total SET amount_text='0' WHERE amount=0",
    )
    .await?;
    Ok(())
}

#[test]
fn pg_collections_preserve_native_types_without_mysql_fallback() -> Result<()> {
    use crate::{Date, PgArray, PgRange};
    #[derive(Model)]
    #[model(name = "schedule.Workshop", table = "schedule_workshop")]
    struct Workshop {
        id: Key<Self>,
        days: PgArray<Date>,
        seats: PgArray<i32>,
        groups: PgArray<i64>,
        tags: PgArray<String>,
        dates: PgRange<Date>,
        count: PgRange<i32>,
        window: Option<PgRange<i64>>,
    }
    let root = tempdir()?;
    let history = super::Migrations::new(root.path()).model::<Workshop>();
    history.make()?;
    let plan = Plan::compile(history.ready()?, Dialect::Postgres)?;
    let ddl = &plan.batches[0].steps[0].sql;
    for kind in [
        "date[]",
        "integer[]",
        "bigint[]",
        "text[]",
        "daterange",
        "int4range",
        "int8range",
    ] {
        assert!(ddl.contains(kind), "{kind} missing from {ddl}");
    }
    assert!(matches!(
        Plan::compile(history.ready()?, Dialect::MySql),
        Err(Error::Schema(_))
    ));
    Ok(())
}
