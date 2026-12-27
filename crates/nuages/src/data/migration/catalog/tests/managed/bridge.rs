//! Reuse the installed catalog fixture, including a real PostgreSQL UUID
//! cursor. A source change behind that cursor must block cutover.
use crate::{
    App, Application, Error, Project, Result,
    data::{Backfill, Date, Decimal, LocalTime, Model, UtcDateTime, UuidKey},
    db::Dialect,
};

type Price = Decimal<18, 4>;

#[derive(Model)]
#[model(name = "archive.Change", table = "archive_change")]
pub(super) struct Change {
    #[column(native)]
    id: UuidKey<Self>,
    price: Price,
    #[column(native)]
    destination: Option<Price>,
    day: Date,
    #[column(native)]
    new_day: Option<Date>,
    #[column(native)]
    instant: UtcDateTime,
    old_instant: Option<UtcDateTime>,
    clock: LocalTime,
    #[column(native)]
    new_clock: Option<LocalTime>,
    #[column(native)]
    confirmed: bool,
    old_flag: Option<bool>,
    #[column(native)]
    other_scale: Option<Decimal<18, 2>>,
}

#[test]
fn a_storage_copy_is_not_a_rescale_or_a_replacement_for_permissions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = App::new("storage").model::<Change>().project(dir.path())?;
    project.migrations().make()?;
    for (source, target) in [
        ("price", "other_scale"),
        ("price", "new_day"),
        ("new_day", "day"),
        ("new_day", "old_flag"),
        ("id", "destination"),
    ] {
        assert!(matches!(
            project.backfill(&Backfill::copy::<Change>(source, target)),
            Err(Error::Schema(_))
        ));
    }
    #[derive(Model)]
    #[model(name="archive.Protected",table="archive_protected",audit=Required)]
    #[schema(fields(id, price, public_price))]
    struct Protected {
        id: crate::data::Key<Self>,
        price: Price,
        #[column(native)]
        public_price: Option<Price>,
        #[column(native)]
        internal_price: Option<Price>,
    }
    let other = tempfile::tempdir()?;
    let admin = App::new("staff")
        .model::<Protected>()
        .project(other.path())?;
    admin.migrations().make()?;
    let copy = |target| admin.backfill(&Backfill::copy::<Protected>("price", target));
    assert!(matches!(copy("public_price"), Err(Error::Schema(_))));
    assert_eq!(copy("internal_price")?.version(), 3);
    Ok(())
}

#[test]
fn conditional_indexes_report_the_engines_actual_boolean_predicate() -> Result<()> {
    #[derive(Model)]
    #[model(
        name = "archive.Indexed",
        table = "archive_indexed",
        unique_if(code, open)
    )]
    struct Indexed {
        id: crate::data::Key<Self>,
        code: i64,
        #[column(native)]
        open: bool,
    }
    let root = tempfile::tempdir()?;
    let files = crate::data::Migrations::new(root.path()).model::<Indexed>();
    for (driver, expected) in [(Dialect::Postgres, "true"), (Dialect::Sqlite, "1")] {
        let plan = files.constraints(driver)?;
        let key = &plan.models[Indexed::NAME].conditional_unique[0];
        assert_eq!(key.predicate, format!("(\"open\" = {expected})"));
    }
    Ok(())
}

pub(super) async fn exercise(project: &Project, app: &Application, driver: Dialect) -> Result<()> {
    let c = Change::cols();
    let rows = Change::query();
    let source: Price = "99999999999999.9998".parse()?;
    let revised: Price = "99999999999999.9999".parse()?;
    let day: Date = "1969-12-31".parse()?;
    let instant: UtcDateTime = "1969-12-31T23:59:59.999999Z".parse()?;
    let clock: LocalTime = "00:00:00.000001".parse()?;
    let values = || {
        vec![
            c.price.set(source),
            c.day.set(day),
            c.instant.set(instant),
            c.clock.set(clock),
            c.confirmed.set(true),
        ]
    };
    let mut tx = app.transaction().await?;
    tx.insert_many(vec![values(), values()]).await?;
    let ids = tx.keys(&rows).await?;
    tx.commit().await?;

    let plan = |from, to| project.backfill(&Backfill::copy::<Change>(from, to));
    let money = plan("price", "destination")?;
    assert_eq!(money.version(), 3);
    // The CLI carries a model name while Rust also remembers the concrete
    // TypeId. A saved checkpoint must identify the same conversion for both.
    let named = project.backfill(&Backfill::named(Change::NAME, "price", "destination"))?;
    assert_eq!(money.fingerprint(), named.fingerprint());
    let first = project.backfill_resume(&money, "prices", 1).await?;
    assert_eq!(first.step.next, Some(ids[0].into()));
    assert_eq!(first.step.filled, 1);

    let mut tx = app.transaction().await?;
    tx.update(&rows, ids[0], None, vec![c.price.set(revised)])
        .await?;
    tx.commit().await?;
    let resumed = project.backfill_resume(&named, "prices", 2).await?;
    let summary = resumed.progress.unwrap();
    assert_eq!(
        (summary.matched, summary.pending, summary.mismatched),
        (1, 0, 1)
    );
    assert_eq!(summary.first_mismatch, Some(ids[0].into()));
    assert!(project.backfill_step(&money, None, 2).await.is_err());

    // The two prices differ below the precision of a double at this
    // magnitude. The maintenance worker never replaces a non-null price.
    let mut tx = app.transaction().await?;
    assert_eq!(tx.get(&rows, ids[0]).await?.destination, Some(source));
    tx.update(&rows, ids[0], None, vec![c.destination.set(Some(revised))])
        .await?;
    tx.commit().await?;
    assert!(
        project
            .backfill_resume(&money, "prices", 2)
            .await?
            .is_complete()
    );

    let dates = plan("day", "new_day")?;
    if driver == Dialect::MySql {
        let mut tx = app.transaction().await?;
        tx.update(&rows, ids[1], None, vec![c.day.set("0999-12-31".parse()?)])
            .await?;
        tx.commit().await?;
        assert!(matches!(
            project.backfill_status(&dates).await,
            Err(Error::Schema(_))
        ));
        assert!(project.backfill_step(&dates, None, 10).await.is_err());
        let mut tx = app.transaction().await?;
        assert_eq!(tx.count(&rows.refine(c.new_day.is_null())).await?, 2);
        tx.update(&rows, ids[1], None, vec![c.day.set(day)]).await?;
        tx.commit().await?;
    }
    for rule in [
        dates,
        plan("instant", "old_instant")?,
        plan("clock", "new_clock")?,
        plan("confirmed", "old_flag")?,
    ] {
        assert_eq!(project.backfill_step(&rule, None, 10).await?.filled, 2);
        assert_eq!(project.backfill_step(&rule, None, 10).await?.filled, 0);
        assert!(project.backfill_status(&rule).await?.is_complete());
    }
    let mut tx = app.snapshot().await?;
    for row in tx.all(&rows).await? {
        assert_eq!(row.new_day, Some(day));
        assert_eq!(row.new_clock, Some(clock));
        assert_eq!(row.old_instant, Some(instant));
        assert_eq!(row.old_flag, Some(true));
        assert_eq!(row.destination, Some(row.price));
    }
    tx.commit().await
}
