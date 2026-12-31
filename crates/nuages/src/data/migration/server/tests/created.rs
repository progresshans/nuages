//! An InnoDB operation marker can survive a separate edit to a declared
//! column. Simulate a lost session after DDL but before recording progress.
use super::super::{Catalog, Fact, Migrations, Plan, mysql};
use super::{App, AssertSqlSafe, Dialect, Error, Key, Model, Result};
use sqlx::MySqlPool;

#[derive(Model)]
#[model(name = "meter.Reading", table = "meter_reading")]
struct Initial {
    id: Key<Self>,
    #[column(db_column = "amount")]
    units: i64,
    #[column(db_comment = "Meter's identifier")]
    meter: Option<i64>,
    #[column(generated = units * 2)]
    doubled: i64,
}

#[derive(Model)]
#[model(name = "meter.Reading", table = "meter_reading")]
struct Current {
    id: Key<Self>,
    #[column(db_column = "amount")]
    units: i64,
    #[column(db_comment = "Meter's identifier")]
    meter: Option<i64>,
    #[column(generated = units * 2)]
    doubled: i64,
    #[column(generated = units + 3)]
    adjusted: i64,
}

pub(super) fn register(app: App) -> App {
    app.model::<Current>()
}

#[test]
fn interrupted_additions_require_matching_column_comments_and_storage() -> Result<()> {
    let root = tempfile::tempdir()?;
    Migrations::new(root.path()).model::<Initial>().make()?;
    let migrations = Migrations::new(root.path()).model::<Current>();
    migrations.make()?;
    let plan = Plan::compile(migrations.ready()?, Dialect::MySql)?;
    let create = &plan.batches[0];
    let add = &plan.batches[1];
    let fact = |kind, name: &str, stamp: &str, detail: String| Fact {
        table: "meter_reading".into(),
        kind,
        name: name.into(),
        stamp: stamp.into(),
        detail,
    };
    let formula = |extra: &str, expr: &str| {
        serde_json::json!(["bigint", "NO", 3, null, null, extra, expr]).to_string()
    };
    let table = |comment: &str, expression: &str| {
        Catalog(
            [
                fact(
                    "table",
                    "meter_reading",
                    &create.steps[0].marker,
                    String::new(),
                ),
                fact("column", "meter", comment, String::new()),
                fact(
                    "column",
                    "doubled",
                    "",
                    formula("STORED GENERATED", expression),
                ),
            ]
            .into(),
        )
    };
    let mut records = vec![(
        create.id,
        create.checksum.clone(),
        create.ddl_checksum.clone(),
        "applying".into(),
        0,
        Catalog::default().hash()?,
    )];
    let physical = "(`amount` * 2)";
    let comment = "Meter's identifier";
    let before = table(comment, physical);
    assert_eq!(plan.state(&records, &before, None)?.observed, 1);
    for changed in [
        table("different", physical),
        table(comment, "(`amount` + 2)"),
    ] {
        assert!(matches!(
            plan.state(&records, &changed, None),
            Err(Error::Schema(_))
        ));
    }
    records[0].3 = "applied".into();
    records[0].4 = 1;
    records[0].5 = before.hash()?;
    records.push((
        add.id,
        add.checksum.clone(),
        add.ddl_checksum.clone(),
        "applying".into(),
        0,
        before.hash()?,
    ));
    let added = |extra: &str, expression: &str| {
        let mut catalog = table(comment, physical);
        catalog.0.insert(fact(
            "column",
            "adjusted",
            &add.steps[0].marker,
            formula(extra, expression),
        ));
        plan.state(&records, &catalog, None)
    };
    let declared = "(`amount` + 3)";
    assert_eq!(added("STORED GENERATED", declared)?.observed, 1);
    for result in [
        added("VIRTUAL GENERATED", declared),
        added("STORED GENERATED", "(`amount` + 4)"),
        added("STORED GENERATED", "(`units` + 3)"),
        added("", ""),
    ] {
        assert!(matches!(result, Err(Error::Schema(_))));
    }
    Ok(())
}

async fn interrupted(pool: &MySqlPool, current: &Migrations) -> Result<String> {
    let plan = Plan::compile(current.ready()?, Dialect::MySql)?;
    let batch = plan.batches.last().unwrap();
    assert_eq!(batch.steps.len(), 1);
    let mut conn = pool.acquire().await?;
    conn.close_on_drop();
    let catalog = mysql::catalog(&mut conn, &plan).await?;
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
    let step = &batch.steps[0];
    mysql::execute_step(&mut conn, step, &catalog, &before, batch.id, 0).await?;
    Ok(step.sql.clone())
}

pub(super) async fn exercise(
    pool: &MySqlPool,
    base: &impl Fn() -> App,
    root: &std::path::Path,
) -> Result<()> {
    let first = base().model::<Initial>().project(root)?;
    first.migrations().make()?;
    interrupted(pool, first.migrations()).await?;
    sqlx::query("ALTER TABLE meter_reading MODIFY COLUMN meter BIGINT NULL COMMENT 'Changed'")
        .execute(pool)
        .await?;
    assert!(matches!(
        first.migration_command("apply").await,
        Err(Error::Schema(_))
    ));
    sqlx::query(
        "ALTER TABLE meter_reading MODIFY COLUMN meter BIGINT NULL COMMENT 'Meter''s identifier'",
    )
    .execute(pool)
    .await?;
    first.migration_command("apply").await?;
    sqlx::query("INSERT INTO meter_reading (amount) VALUES (7)")
        .execute(pool)
        .await?;
    let next = register(base()).project(root)?;
    next.migrations().make()?;
    // Leave the recovery comment unchanged while changing only the expression.
    let add = interrupted(pool, next.migrations()).await?;
    let restore = add.replacen(" ADD COLUMN ", " MODIFY COLUMN ", 1);
    let changed = restore.replacen(" + 3)", " + 4)", 1);
    assert_ne!(changed, restore);
    sqlx::query(AssertSqlSafe(changed)).execute(pool).await?;
    assert!(matches!(
        next.migration_command("apply").await,
        Err(Error::Schema(_))
    ));
    sqlx::query(AssertSqlSafe(restore)).execute(pool).await?;
    next.migration_command("apply").await?;
    assert_eq!(
        next.migration_status().await?.entries.last().unwrap().state,
        crate::data::MigrationState::Applied
    );
    let values: (i64, i64, i64) =
        sqlx::query_as("SELECT amount,doubled,adjusted FROM meter_reading")
            .fetch_one(pool)
            .await?;
    assert_eq!(values, (7, 14, 10));
    Ok(())
}
