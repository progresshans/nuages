//! One series of field changes on existing data, shared by the three engines.
use super::Upgrade;
use crate::{
    App, Error, Result,
    data::{Key, Model},
    db::{self, Pool},
};
use std::path::Path;

#[derive(Model)]
#[model(name = "checks.Seat", table = "upgrade_seat")]
struct Initial {
    id: Key<Self>,
    seats: Option<i64>,
    #[column(min = 0)]
    credits: i64,
    listed: bool,
    confirmed: Option<bool>,
}

#[derive(Model)]
#[model(name = "checks.Seat", table = "upgrade_seat")]
struct Limited {
    id: Key<Self>,
    #[column(min = 1)]
    seats: Option<i64>,
    #[column(min = -3)]
    credits: i64,
    #[column(default = true)]
    listed: bool,
    #[column(default = false)]
    confirmed: Option<bool>,
}

#[derive(Model)]
#[model(name = "checks.Seat", table = "upgrade_seat")]
struct Revised {
    id: Key<Self>,
    seats: Option<i64>,
    #[column(min = -3)]
    credits: i64,
    #[column(default = false)]
    listed: bool,
    #[column(default = false)]
    confirmed: Option<bool>,
}

#[derive(Model)]
#[model(name = "checks.Seat", table = "upgrade_seat")]
struct Final {
    id: Key<Self>,
    seats: Option<i64>,
    #[column(min = -3)]
    credits: i64,
    listed: bool,
    #[column(default = false)]
    confirmed: Option<bool>,
}

pub(super) fn register(app: App) -> App {
    app.model::<Final>()
}

fn limits() -> [Upgrade; 4] {
    [
        Upgrade::minimum::<Limited>("credits"),
        Upgrade::minimum::<Limited>("seats"),
        Upgrade::bool_default::<Limited>("listed"),
        Upgrade::bool_default::<Limited>("confirmed"),
    ]
}

pub(super) async fn exercise(pool: &Pool, app: &impl Fn() -> App, path: &Path) -> Result<()> {
    let initial = app().model::<Initial>().project(path)?;
    initial.migrations().make()?;
    initial.migration_command("apply").await?;
    db::query("INSERT INTO upgrade_seat(seats,credits,listed) VALUES (0,0,0),(NULL,0,1)")
        .execute(pool)
        .await?;

    let limited = app().model::<Limited>().project(path)?;
    let m = limited.migrations();
    assert!(m.make().is_err());
    let file = m.make_with(&limits())?.unwrap();
    let bytes = std::fs::read(&file)?;
    let plan = limited.migration_command("plan").await?;
    let status = limited.migration_command("status").await?;
    let failed = limited.migration_command("apply").await.unwrap_err();
    assert!(matches!(failed, Error::Schema(_)) && failed.to_string().contains("checks.Seat.seats"));
    // No earlier edit in the same migration may have reached the journal,
    // even on MySQL. The previous schema remains usable until data is fixed.
    assert_eq!(limited.migration_command("plan").await?, plan);
    assert_eq!(limited.migration_command("status").await?, status);
    assert!(
        db::query("UPDATE upgrade_seat SET credits=-1")
            .execute(pool)
            .await
            .is_err()
    );
    assert!(
        db::query("INSERT INTO upgrade_seat(credits) VALUES (0)")
            .execute(pool)
            .await
            .is_err()
    );
    db::query("UPDATE upgrade_seat SET seats=1 WHERE seats=0")
        .execute(pool)
        .await?;
    limited.migration_command("apply").await?;
    assert_eq!(std::fs::read(file)?, bytes);
    let rows: Vec<(Option<i64>, bool)> =
        db::query_as("SELECT seats,listed FROM upgrade_seat ORDER BY id")
            .fetch_all(pool)
            .await?;
    assert_eq!(rows, vec![(Some(1), false), (None, true)]);
    assert!(
        db::query("INSERT INTO upgrade_seat(seats,credits) VALUES (0,0)")
            .execute(pool)
            .await
            .is_err()
    );
    assert!(
        db::query("INSERT INTO upgrade_seat(credits) VALUES (-4)")
            .execute(pool)
            .await
            .is_err()
    );
    db::query("INSERT INTO upgrade_seat(credits) VALUES (-3)")
        .execute(pool)
        .await?;

    let revised = app().model::<Revised>().project(path)?;
    revised.migrations().make_with(&[
        Upgrade::minimum::<Revised>("seats"),
        Upgrade::bool_default::<Revised>("listed"),
    ])?;
    revised.migration_command("apply").await?;
    db::query("INSERT INTO upgrade_seat(seats,credits) VALUES (-1,0)")
        .execute(pool)
        .await?;

    let last = register(app()).project(path)?;
    last.migrations()
        .make_with(&[Upgrade::bool_default::<Final>("listed")])?;
    last.migration_command("apply").await?;
    last.migration_command("apply").await?;
    assert!(
        db::query("INSERT INTO upgrade_seat(credits) VALUES (0)")
            .execute(pool)
            .await
            .is_err()
    );
    let flags: Vec<(bool, Option<bool>)> =
        db::query_as("SELECT listed,confirmed FROM upgrade_seat ORDER BY id")
            .fetch_all(pool)
            .await?;
    assert_eq!(
        flags,
        [
            (false, None),
            (true, None),
            (true, Some(false)),
            (false, Some(false))
        ]
    );
    last.migration_command("status").await?;
    Ok(())
}

#[test]
fn rule_changes_do_not_infer_types_or_repair_other_field_changes() -> Result<()> {
    use super::{Migrations, upgrade};

    let dir = tempfile::tempdir()?;
    let before = Migrations::new(dir.path()).model::<Initial>().schema()?;
    let mut after = Migrations::new(dir.path()).model::<Limited>().schema()?;
    let edits = limits();
    let changes = upgrade::requested(&before, &mut after, &edits)?;
    assert!(upgrade::replay(&before, &after, &changes)?);
    assert!(upgrade::requested(&before, &mut before.clone(), &edits).is_err());
    assert!(
        upgrade::requested(
            &before,
            &mut after.clone(),
            &[Upgrade::minimum::<Limited>("listed")]
        )
        .is_err()
    );
    let table = after.models.get_mut(Limited::NAME).unwrap();
    table
        .columns
        .iter_mut()
        .find(|c| c.name == "confirmed")
        .unwrap()
        .nullable = false;
    assert!(!matches!(
        upgrade::replay(&before, &after, &changes),
        Ok(true)
    ));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn existing_rows_block_tightening_until_repaired() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = || App::new("Seats");
    std::fs::create_dir(dir.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(dir.path(), 1, db::Open::Apply)
        .await?;
    exercise(&pool, &app, dir.path()).await?;
    pool.close().await;
    Ok(())
}
