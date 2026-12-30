//! One real migration chain for SQLite and the isolated server suites.
use crate::{
    App, Date, Decimal, Error, LocalTime, Result, UtcDateTime,
    data::{Filter, Migrations, Model, QuerySet, Upgrade, UuidKey},
    db::{self, Pool},
};
use std::path::Path;

pub(in crate::data::migration) mod size;

#[derive(Model)]
#[model(name = "units.Slot", table = "unit_slot")]
struct Raw {
    id: UuidKey<Self>,
    amount: i64,
    day_no: i64,
    start_us: Option<i64>,
    seen_us: i64,
}

#[derive(Model)]
#[model(name = "units.Slot", table = "unit_slot")]
struct Slot {
    id: UuidKey<Self>,
    amount: Decimal<5, 2>,
    day_no: Date,
    start_us: Option<LocalTime>,
    seen_us: UtcDateTime,
}

const FIELDS: [&str; 4] = ["amount", "day_no", "start_us", "seen_us"];
const KEY: &str = "fe537891-3864-4aa8-adba-9941620cca91";
const OTHER: &str = "2ce2138e-a054-4f79-a4e5-46053b4b74af";

pub(in crate::data::migration) fn register(base: App) -> App {
    base.model::<Raw>()
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    app: &impl Fn() -> App,
    root: &Path,
) -> Result<()> {
    let raw = register(app()).project(root)?;
    let old = raw.migrations().make()?.unwrap();
    let initial = std::fs::read(&old)?;
    raw.migration_command("apply").await?;
    db::query(
        "INSERT INTO unit_slot(id,amount,day_no,start_us,seen_us)
               VALUES (?, -99999, -1, 86400000000, -1), (?, 0, 0, NULL, 0)",
    )
    .bind(KEY)
    .bind(OTHER)
    .execute(pool)
    .await?;

    let typed = app().model::<Slot>().project(root)?;
    let migrations = typed.migrations();
    let encode = FIELDS.map(Upgrade::from_units::<Slot>);
    let decode = FIELDS.map(Upgrade::to_units::<Raw>);
    assert!(migrations.make().is_err());
    assert!(migrations.make_with(&decode).is_err());
    let file = migrations.make_with(&encode)?.unwrap();
    let saved = std::fs::read(&file)?;
    let status = typed.migration_command("status").await?;
    for command in ["plan", "apply"] {
        let Err(Error::Schema(message)) = typed.migration_command(command).await else {
            panic!("expected an out-of-range time");
        };
        assert!(message.contains("unit_slot.start_us"));
        assert!(message.contains(KEY));
        assert!(!message.contains("86400000000"));
    }
    assert_eq!(typed.migration_command("status").await?, status);
    // Even the earlier amount constraint must not have been installed.
    db::query("UPDATE unit_slot SET start_us=86399999999,amount=-100000 WHERE id=?")
        .bind(KEY)
        .execute(pool)
        .await?;
    let failure = typed.migration_command("apply").await.unwrap_err();
    assert!(failure.to_string().contains("unit_slot.amount"));
    assert!(failure.to_string().contains(KEY));
    db::query("UPDATE unit_slot SET amount=-99999 WHERE id=?")
        .bind(KEY)
        .execute(pool)
        .await?;
    typed.migration_command("plan").await?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != db::Dialect::Sqlite {
        super::super::server::tests::interrupt_units(pool, migrations).await?;
    }
    typed.migration_command("apply").await?;
    typed.migration_command("apply").await?;
    assert_eq!(saved, std::fs::read(file)?);
    assert!(migrations.make()?.is_none());

    let running = typed.start().await?;
    let mut tx = running.transaction().await?;
    let slots = QuerySet::<Slot>::new(Filter::all());
    let row = tx.get(&slots, KEY.parse::<UuidKey<Slot>>()?).await?;
    assert_eq!(row.amount.to_string(), "-999.99");
    assert_eq!(row.day_no.to_string(), "1969-12-31");
    assert_eq!(row.start_us.unwrap().to_string(), "23:59:59.999999");
    assert_eq!(row.seen_us.to_string(), "1969-12-31T23:59:59.999999Z");
    assert!(
        tx.get(&slots, OTHER.parse::<UuidKey<Slot>>()?)
            .await?
            .start_us
            .is_none()
    );
    tx.rollback().await?;
    running.close().await;
    for sql in [
        "UPDATE unit_slot SET amount=100000",
        "UPDATE unit_slot SET start_us=-1",
        "UPDATE unit_slot SET day_no=2932897",
        "UPDATE unit_slot SET seen_us=9223372036854775807",
    ] {
        assert!(matches!(
            db::query(sql).execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ));
    }

    let migrations = raw.migrations();
    assert!(migrations.make_with(&encode).is_err());
    migrations.make_with(&decode)?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != db::Dialect::Sqlite {
        super::super::server::tests::interrupt_units(pool, migrations).await?;
    }
    raw.migration_command("apply").await?;
    let data: (i64, i64, Option<i64>, i64) =
        db::query_as("SELECT amount,day_no,start_us,seen_us FROM unit_slot WHERE id=?")
            .bind(KEY)
            .fetch_one(pool)
            .await?;
    assert_eq!(data, (-99999, -1, Some(86_399_999_999), -1));
    db::query(
        "UPDATE unit_slot SET amount=100000,day_no=2932897,start_us=-1,seen_us=9223372036854775807",
    )
    .execute(pool)
    .await?;
    assert_eq!(initial, std::fs::read(old)?);
    assert!(migrations.make()?.is_none());
    raw.migration_command("status").await?;
    Ok(())
}

#[test]
fn reject_reinterpreted_units_and_column_rules() -> Result<()> {
    use super::{Edit, Kind, Table};
    use crate::data::{CheckExpr, LiteralDefault};
    fn column<'t>(table: &'t mut Table, name: &str) -> &'t mut super::super::schema::Column {
        table.columns.iter_mut().find(|c| c.name == name).unwrap()
    }
    let raw = Table::from_model::<Raw>()?;
    let typed = Table::from_model::<Slot>()?;
    let rejects = |before: &Table, after: &Table, field: &str| {
        let edit = Edit::FromUnits {
            field: field.into(),
        };
        assert!(matches!(
            super::transform(before, after, &mut before.clone(), &edit),
            Err(Error::Schema(_))
        ));
    };
    let mut changed = typed.clone();
    column(&mut changed, "amount").kind = Kind::Decimal {
        precision: 5,
        scale: 3,
    };
    rejects(&typed, &changed, "amount");
    rejects(&raw, &typed, "id");
    for kind in [Kind::Bool, Kind::Text, Kind::Revision, Kind::Ref] {
        column(&mut changed, "amount").kind = kind;
        rejects(&raw, &changed, "amount");
    }
    let mut required = typed.clone();
    column(&mut required, "start_us").nullable = false;
    rejects(&raw, &required, "start_us");
    let mut minimum = raw.clone();
    column(&mut minimum, "amount").min = Some(0);
    rejects(&minimum, &typed, "amount");
    let mut default = raw.clone();
    column(&mut default, "amount").literal_default = Some(LiteralDefault::Integer(0));
    rejects(&default, &typed, "amount");

    let mut before = raw;
    let mut after = typed;
    for table in [&mut before, &mut after] {
        table.indexes.push(vec!["amount".into()]);
        table.unique.push(vec!["day_no".into(), "seen_us".into()]);
        table.checks.push(CheckExpr::Null {
            column: "start_us".into(),
            negated: true,
        });
    }
    for field in FIELDS {
        rejects(&before, &after, field);
    }
    Ok(())
}

#[test]
fn replay_rechecks_the_direction_against_both_snapshots() -> Result<()> {
    let dir = tempfile::tempdir()?;
    Migrations::new(dir.path()).model::<Raw>().make()?;
    let typed = Migrations::new(dir.path()).model::<Slot>();
    let file = typed
        .make_with(&FIELDS.map(Upgrade::from_units::<Slot>))?
        .unwrap();
    let mut entry: serde_json::Value = serde_json::from_slice(&std::fs::read(&file)?)?;
    entry["operations"][0]["edits"][0]["operation"] = "to_units".into();
    std::fs::write(file, serde_json::to_vec(&entry)?)?;
    assert!(matches!(typed.make(), Err(Error::Schema(_))));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn units_round_trip_with_repair_and_retry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("Units"), dir.path()).await?;
    pool.close().await;
    Ok(())
}
