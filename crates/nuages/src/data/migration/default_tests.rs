//! One chain for SQLite and the isolated server tests. Defaults on a new
//! column and the values chosen for its historical rows are independent.
use super::{Migrations, Upgrade};
use crate::{
    App, Error, Result,
    data::{Key, Model},
    db::{self, Pool},
};
use std::path::Path;

const LABEL: &str = "한'\\; DROP TABLE literal_plan; -- ?";

#[derive(Model)]
#[model(name = "literal.Initial", table = "literal_initial", index(code))]
struct Fresh {
    id: Key<Self>,
    #[column(default = -9223372036854775808)]
    units: i64,
    #[column(default = "한'\\; DROP TABLE literal_plan; -- ?", max_len = 64)]
    code: String,
    #[column(default = true)]
    enabled: bool,
}

#[derive(Model)]
#[model(name = "literal.Plan", table = "literal_plan")]
struct Before {
    id: Key<Self>,
    #[column(min = -10)]
    amount: Option<i64>,
    #[column(max_len = 64)]
    label: Option<String>,
}

#[derive(Model)]
#[model(name = "literal.Plan", table = "literal_plan")]
struct Added {
    id: Key<Self>,
    #[column(min = -10, default = -7)]
    amount: Option<i64>,
    #[column(max_len = 64, default = "한'\\; DROP TABLE literal_plan; -- ?")]
    label: Option<String>,
    #[column(min = 0, default = 42)]
    seats: i64,
    #[column(default = "draft")]
    state: String,
}

#[derive(Model)]
#[model(name = "literal.Plan", table = "literal_plan")]
struct Changed {
    id: Key<Self>,
    #[column(min = -10, default = 9223372036854775807)]
    amount: Option<i64>,
    #[column(max_len = 64, default = "")]
    label: Option<String>,
    #[column(min = 0, default = 42)]
    seats: i64,
    #[column(default = "draft")]
    state: String,
}

#[derive(Model)]
#[model(name = "literal.Plan", table = "literal_plan")]
struct Final {
    id: Key<Self>,
    #[column(min = -10)]
    amount: Option<i64>,
    #[column(max_len = 64)]
    label: Option<String>,
    #[column(min = 0, default = 42)]
    seats: i64,
    #[column(default = "draft")]
    state: String,
}

#[derive(Model)]
#[model(name = "literal.Quote", table = "literal_quote")]
struct Quoted {
    id: Key<Self>,
    previous: crate::WideDecimal<38, 10>,
    #[column(native, unique)]
    previous_native: Option<crate::WideDecimal<38, 10>>,
}

#[derive(Model)]
#[model(name = "literal.Quote", table = "literal_quote")]
struct Quote {
    id: Key<Self>,
    amount: crate::WideDecimal<38, 10>,
    #[column(native, unique)]
    native_amount: Option<crate::WideDecimal<38, 10>>,
}

pub(super) fn register(app: App) -> App {
    app.model::<Fresh>().model::<Final>().model::<Quote>()
}

fn change<M: Model>() -> [Upgrade; 2] {
    [
        Upgrade::literal_default::<M>("amount"),
        Upgrade::literal_default::<M>("label"),
    ]
}

fn add(seats: i64) -> [Upgrade; 4] {
    let [amount, label] = change::<Added>();
    [
        amount,
        label,
        Upgrade::fill_integer::<Added>("seats", seats),
        Upgrade::fill::<Added>("state", "old"),
    ]
}

pub(super) async fn exercise(pool: &Pool, base: &impl Fn() -> App, root: &Path) -> Result<()> {
    let app = || base().model::<Fresh>().model::<Quote>();
    let first = base()
        .model::<Fresh>()
        .model::<Quoted>()
        .model::<Before>()
        .project(root)?;
    let path = first.migrations().make()?.unwrap();
    let original = std::fs::read(&path)?;
    first.migration_command("apply").await?;
    db::query("INSERT INTO literal_initial(enabled) VALUES (1)")
        .execute(pool)
        .await?;
    let row: (i64, String) = db::query_as("SELECT units,code FROM literal_initial")
        .fetch_one(pool)
        .await?;
    assert_eq!(row, (i64::MIN, LABEL.into()));
    db::query("INSERT INTO literal_plan(amount,label) VALUES (NULL,NULL),(5,'')")
        .execute(pool)
        .await?;

    // Force a non-indexed CHANGE COLUMN and disconnect after DDL.
    // An equivalent-looking CHECK with a wider range must not pass.
    let price = "199999999999999999999999999999999999999";
    db::query(
        "INSERT INTO literal_quote(previous) VALUES ('199999999999999999999999999999999999999')",
    )
    .execute(pool)
    .await?;
    let renamed = app().model::<Before>().project(root)?;
    let m = renamed.migrations();
    m.make_with(&[
        Upgrade::rename::<Quote>("previous", "amount"),
        // Native DECIMAL has no separate MySQL CHECK, even when the
        // unique index follows the new column through the same ALTER.
        Upgrade::rename::<Quote>("previous_native", "native_amount"),
    ])?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != db::Dialect::Sqlite {
        super::server::tests::interrupt_rename(pool, m).await?;
    }
    renamed.migration_command("apply").await?;
    let (stored,): (String,) =
        db::query_as("SELECT amount FROM literal_quote WHERE native_amount IS NULL")
            .fetch_one(pool)
            .await?;
    assert_eq!(stored, price);
    assert!(
        db::query(
            "INSERT INTO literal_quote(amount) VALUES ('200000000000000000000000000000000000000')"
        )
        .execute(pool)
        .await
        .is_err()
    );

    let added = app().model::<Added>().project(root)?;
    let m = added.migrations();
    assert!(m.make().is_err());
    assert!(m.make_with(&change::<Added>()).is_err());
    assert!(m.make_with(&add(-1)).is_err());
    m.make_with(&add(7))?;
    added.migration_command("apply").await?;
    db::query("INSERT INTO literal_plan(state) VALUES ('first')")
        .execute(pool)
        .await?;

    let changed = app().model::<Changed>().project(root)?;
    let m = changed.migrations();
    assert!(m.make().is_err());
    m.make_with(&change::<Changed>())?;
    #[cfg(any(feature = "postgres", feature = "mysql"))]
    if pool.dialect() != db::Dialect::Sqlite {
        super::server::tests::interrupt_defaults(pool, m).await?;
    }
    changed.migration_command("apply").await?;
    db::query("INSERT INTO literal_plan(seats) VALUES (88)")
        .execute(pool)
        .await?;

    let last = register(base()).project(root)?;
    last.migrations().make_with(&change::<Final>())?;
    last.migration_command("apply").await?;
    last.migration_command("apply").await?;
    db::query("INSERT INTO literal_plan(state) VALUES ('last')")
        .execute(pool)
        .await?;
    let rows: Vec<(Option<i64>, Option<String>, i64, String)> =
        db::query_as("SELECT amount,label,seats,state FROM literal_plan ORDER BY id")
            .fetch_all(pool)
            .await?;
    assert_eq!(
        rows,
        [
            (None, None, 7, "old".into()),
            (Some(5), Some(String::new()), 7, "old".into()),
            (Some(-7), Some(LABEL.into()), 42, "first".into()),
            (Some(i64::MAX), Some(String::new()), 88, "draft".into()),
            (None, None, 42, "last".into()),
        ]
    );
    assert_eq!(original, std::fs::read(path)?);
    assert!(last.migrations().make()?.is_none());
    last.migration_command("status").await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn defaults_and_fills_are_replayed_from_the_snapshots() -> Result<()> {
    use sqlx::{Connection, SqliteConnection};
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    let app = || App::new("Defaults");
    exercise(&pool, &app, dir.path()).await?;
    pool.close().await;
    let mut fresh = SqliteConnection::connect("sqlite::memory:").await?;
    let current = register(app()).project(dir.path())?;
    current.migrations().apply(&mut fresh).await?;
    sqlx::query("INSERT INTO literal_plan DEFAULT VALUES")
        .execute(&mut fresh)
        .await?;
    let row: (i64, String) = sqlx::query_as("SELECT seats,state FROM literal_plan")
        .fetch_one(&mut fresh)
        .await?;
    assert_eq!(row, (42, "draft".into()));
    Ok(())
}

#[test]
fn legacy_boolean_metadata_is_unchanged_and_conflicting_default_types_fail() -> Result<()> {
    use crate::data::LiteralDefault;
    let dir = tempfile::tempdir()?;
    let mut schema = Migrations::new(dir.path()).model::<Fresh>().schema()?;
    let flags = Fresh::ENABLED.field();
    assert_eq!(flags.default, Some(true));
    assert!(flags.literal_default.is_none());
    assert_eq!(flags.default_value(), Some(true.into()));
    let stored = schema.models[Fresh::NAME].column("enabled")?;
    let json = serde_json::to_value(stored)?;
    assert_eq!(json["default"], true);
    assert!(json.get("literal_default").is_none());
    // A hand-edited history must pass the same validation as declarations.
    let table = schema.models.get_mut(Fresh::NAME).unwrap();
    let flag = table
        .columns
        .iter_mut()
        .find(|c| c.name == "enabled")
        .unwrap();
    flag.literal_default = Some(LiteralDefault::Integer(1));
    assert!(matches!(schema.catalog(), Err(Error::Schema(_))));
    Ok(())
}

#[test]
fn invalid_literals_are_rejected_before_any_file_is_created() -> Result<()> {
    #[derive(Model)]
    #[model(name = "literal.Invalid", table = "literal_invalid")]
    struct TooSmall {
        id: Key<Self>,
        #[column(min = 0, default = -1)]
        seats: i64,
    }
    #[derive(Model)]
    #[model(name = "literal.Excess", table = "literal_excess")]
    struct TooLarge {
        id: Key<Self>,
        #[column(default = 65536)]
        seats: u16,
    }
    #[derive(Model)]
    #[model(name = "literal.Label", table = "literal_label")]
    struct TooLong {
        id: Key<Self>,
        #[column(max_len = 1, default = "한글")]
        label: String,
    }
    #[derive(Model)]
    #[model(name = "literal.Nul", table = "literal_nul")]
    struct Nul {
        id: Key<Self>,
        #[column(default = "a\0b")]
        label: String,
    }
    let dir = tempfile::tempdir()?;
    let init = || Migrations::new(dir.path());
    for invalid in [
        init().model::<TooSmall>(),
        init().model::<TooLarge>(),
        init().model::<TooLong>(),
        init().model::<Nul>(),
    ] {
        assert!(matches!(invalid.make(), Err(Error::Schema(_))));
    }
    assert!(std::fs::read_dir(dir.path())?.next().is_none());
    Ok(())
}
