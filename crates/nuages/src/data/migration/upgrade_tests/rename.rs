//! Rename stored scalars in a live table, with the same migration on all engines.
pub(in crate::data::migration) mod constrained;

use crate::{
    App, Date, Decimal, Error, JsonDocument, LocalTime, Result, UtcDateTime,
    data::{Filter, Key, Model, QuerySet, Upgrade},
    db::{self, Pool},
};
use std::{fs, path::Path};

#[derive(Model)]
#[model(name = "festival.Show", table = "rename_show")]
struct Original {
    id: Key<Self>,
    #[column(default = true)]
    enabled: bool,
    starts_on: Date,
    local_start: Option<LocalTime>,
    checked_at: UtcDateTime,
    fee: Decimal<5, 2>,
    payload: Option<JsonDocument>,
}

#[derive(Model)]
#[model(name = "festival.Show", table = "rename_show")]
struct Show {
    id: Key<Self>,
    #[column(default = true)]
    published: bool,
    show_day: Date,
    doors_at: Option<LocalTime>,
    verified_at: UtcDateTime,
    fee_usd: Decimal<5, 2>,
    extras: Option<JsonDocument>,
}

fn edits() -> [Upgrade; 6] {
    [
        ("enabled", "published"),
        ("starts_on", "show_day"),
        ("local_start", "doors_at"),
        ("checked_at", "verified_at"),
        ("fee", "fee_usd"),
        ("payload", "extras"),
    ]
    .map(|(from, to)| Upgrade::rename::<Show>(from, to))
}

pub(in crate::data::migration) fn register(app: App) -> App {
    app.model::<Show>()
}

#[test]
fn a_rename_cannot_reinterpret_stored_values_or_bypass_column_dependencies() -> Result<()> {
    use super::super::{CheckExpr, Migrations, Table, schema::Column, upgrade};
    use crate::data::Kind;
    let dir = tempfile::tempdir()?;
    let old = Migrations::new(dir.path()).model::<Original>().schema()?;
    let mut new = Migrations::new(dir.path()).model::<Show>().schema()?;
    let operations = upgrade::requested(&old, &mut new, &edits())?;
    assert!(upgrade::replay(&old, &new, &operations)?);
    let refuses = |edit: fn(&mut Table, &mut Table)| {
        let (mut old, mut new) = (old.clone(), new.clone());
        edit(
            old.models.get_mut(Original::NAME).unwrap(),
            new.models.get_mut(Show::NAME).unwrap(),
        );
        assert!(!matches!(
            upgrade::replay(&old, &new, &operations),
            Ok(true)
        ));
    };
    fn field<'a>(table: &'a mut Table, name: &str) -> &'a mut Column {
        table.columns.iter_mut().find(|c| c.name == name).unwrap()
    }
    refuses(|_, after| {
        field(after, "fee_usd").kind = Kind::Decimal {
            precision: 5,
            scale: 1,
        }
    });
    refuses(|_, after| field(after, "published").default = Some(false));
    refuses(|before, _| before.indexes.push(vec!["starts_on".into()]));
    refuses(|before, _| {
        before.checks.push(CheckExpr::Null {
            column: "local_start".into(),
            negated: false,
        })
    });
    refuses(|before, _| field(before, "enabled").unique = true);
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    app: &impl Fn() -> App,
    root: &Path,
) -> Result<()> {
    let old = app().model::<Original>().project(root)?;
    let first = old.migrations().make()?.unwrap();
    let original = fs::read(&first)?;
    old.migration_command("apply").await?;
    let document = r#"{"venue":"서울","serial":123456789012345678901234567890}"#;
    db::query(
        "INSERT INTO rename_show(enabled,starts_on,local_start,checked_at,fee,payload)
         VALUES (0,-1,86399999999,-1,-3572,?), (1,0,NULL,0,0,NULL), (1,0,NULL,0,0,'null')",
    )
    .bind(document)
    .execute(pool)
    .await?;

    let old_id: i64 = db::query_scalar("SELECT id FROM rename_show WHERE enabled=0")
        .fetch_one(pool)
        .await?;
    let new = register(app()).project(root)?;
    let migrations = new.migrations();
    assert!(migrations.preview().is_err());
    assert!(migrations.preview_with(&edits()[1..]).is_err());
    let preview = migrations.preview_with(&edits())?.unwrap();
    assert_eq!(preview.changes.len(), edits().len());
    let second = migrations.make_with(&edits())?.unwrap();
    let bytes = fs::read(&second)?;
    new.migration_command("plan").await?;
    if pool.dialect() == db::Dialect::Sqlite {
        // A view unknown to the app prevents the table rewrite. The original
        // columns and document must still exist before the corrected retry.
        db::query("CREATE VIEW old_show AS SELECT payload FROM rename_show")
            .execute(pool)
            .await?;
        assert!(new.migration_command("apply").await.is_err());
        let kept: String = db::query_scalar(
            "SELECT payload FROM old_show WHERE payload IS NOT NULL AND payload <> 'null'",
        )
        .fetch_one(pool)
        .await?;
        assert_eq!(kept, document);
        db::query("DROP VIEW old_show").execute(pool).await?;
    } else {
        #[cfg(any(feature = "postgres", feature = "mysql"))]
        super::super::server::tests::interrupt_rename(pool, migrations).await?;
    }
    new.migration_command("apply").await?;
    new.migration_command("apply").await?;
    assert_eq!(fs::read(first)?, original);
    assert_eq!(fs::read(second)?, bytes);
    assert!(migrations.preview()?.is_none());
    let saved: String = db::query_scalar("SELECT extras FROM rename_show WHERE published=0")
        .fetch_one(pool)
        .await?;
    assert_eq!(saved, document);

    let running = new.start().await?;
    let mut tx = running.transaction().await?;
    let rows = tx
        .all(&QuerySet::new(Filter::all()).order_by_expr(Show::ID.asc()))
        .await?;
    assert_eq!(rows.len(), 3);
    let one = &rows[0];
    assert_eq!(one.id.get(), old_id);
    assert!(!one.published);
    assert_eq!(one.show_day.to_string(), "1969-12-31");
    assert_eq!(one.doors_at.unwrap().to_string(), "23:59:59.999999");
    assert_eq!(one.verified_at.to_string(), "1969-12-31T23:59:59.999999Z");
    assert_eq!(one.fee_usd.to_string(), "-35.72");
    assert_eq!(one.extras.as_ref().unwrap().as_value()["venue"], "서울");
    assert!(rows[1].doors_at.is_none() && rows[1].extras.is_none());
    assert!(rows[2].extras.as_ref().unwrap().as_value().is_null());
    tx.rollback().await?;
    running.close().await;
    for sql in [
        "UPDATE rename_show SET published=2",
        "UPDATE rename_show SET fee_usd=100000",
        "UPDATE rename_show SET doors_at=-1",
    ] {
        assert!(matches!(
            db::query(sql).execute(pool).await.map_err(Error::from),
            Err(Error::Constraint)
        ));
    }
    db::query("INSERT INTO rename_show(show_day,verified_at,fee_usd) VALUES (1,0,0)")
        .execute(pool)
        .await?;
    let default: i64 = db::query_scalar("SELECT published FROM rename_show WHERE show_day=1")
        .fetch_one(pool)
        .await?;
    assert_eq!(default, 1);
    Ok(())
}

// Run each path on a separately provisioned, empty database. SQLite passes
// the two history files used above; isolated servers author them offline.
pub(in crate::data::migration) async fn fresh(pool: &Pool, dir: &Path, replay: bool) -> Result<()> {
    use super::Migrations;
    let current = Migrations::new(dir).model::<Show>();
    if replay {
        if !dir.exists() {
            Migrations::new(dir).model::<Original>().make()?;
            current.make_with(&edits())?;
        }
    }
    let current = constrained::fresh(dir, replay)?;
    let history = current.ready()?;
    assert_eq!(history.entries.len(), if replay { 4 } else { 1 });
    assert!(history.latest == current.schema()?);
    pool.migrate(&current, "apply").await?;
    pool.migrate(&current, "check").await?;
    constrained::fresh_data(pool).await?;
    let count: i64 = db::query_scalar("SELECT COUNT(*) FROM rename_show")
        .fetch_one(pool)
        .await?;
    assert_eq!(count, 0);
    db::query(
        "INSERT INTO rename_show(show_day,verified_at,fee_usd,extras) VALUES (-1,-3,-3572,'null')",
    )
    .execute(pool)
    .await?;
    let row: (i64, i64, i64, Option<i64>, i64, i64, String) = db::query_as(
        "SELECT id,published,show_day,doors_at,verified_at,fee_usd,extras FROM rename_show",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(row, (1, 1, -1, None, -3, -3572, "null".to_owned()));
    assert!(matches!(
        db::query("UPDATE rename_show SET fee_usd=100000")
            .execute(pool)
            .await
            .map_err(Error::from),
        Err(Error::Constraint)
    ));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn scalar_renames_preserve_values_and_retry_after_a_failed_rebuild() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("Festival"), dir.path()).await?;
    pool.close().await;
    for replay in [true, false] {
        let root = tempfile::tempdir()?;
        let files = root.path().join("migrations");
        if replay {
            fs::create_dir(&files)?;
            for file in ["000001.json", "000002.json"] {
                fs::copy(dir.path().join("migrations").join(file), files.join(file))?;
            }
        }
        fs::create_dir(root.path().join(".local"))?;
        let pool = db::Database::sqlite()
            .connect(root.path(), 1, db::Open::Apply)
            .await?;
        fresh(&pool, &files, replay).await?;
        pool.close().await;
    }
    Ok(())
}
