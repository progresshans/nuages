//! The same rows cross the live backfill and historical migration boundary.
//! One unit at scale 30 must still be visible at the extrema of precision 38.
use crate::{
    App, Application, Error, Project, Result, WideDecimal,
    data::{Backfill, DataMigration, Key, Model, Upgrade},
    db::Pool,
};

type Rate = WideDecimal<38, 30>;
const OP: &str = "archive.rates";
const PAIRS: [(&str, &str); 2] = [("quoted", "booked"), ("reserved_price", "printed")];

#[derive(Model)]
#[model(name = "archive.Rate", table = "archive_rate")]
struct Prices {
    id: Key<Self>,
    quoted: Rate,
    #[column(native)]
    reserved_price: Rate,
    #[column(native)]
    booked: Option<Rate>,
    printed: Option<Rate>,
}

pub(super) fn register(mut app: App) -> App {
    for (i, (from, to)) in PAIRS.into_iter().enumerate() {
        app = app.data_migration(DataMigration::convert(
            OP,
            i as u32 + 1,
            Prices::NAME,
            from,
            to,
        ));
    }
    app.model::<Prices>()
}

pub(super) async fn exercise(project: &Project, app: &Application, pool: &Pool) -> Result<()> {
    let max = 10i128.pow(38) - 1;
    let high = Rate::from_scaled(max)?;
    let low = Rate::from_scaled(-max)?;
    let off_high = Rate::from_scaled(max - 1)?;
    let off_low = Rate::from_scaled(1 - max)?;
    let p = Prices::cols();
    let rows = Prices::query();
    let seed = async || {
        let mut tx = app.transaction().await?;
        let a = tx
            .insert(vec![p.quoted.set(low), p.reserved_price.set(high)])
            .await?;
        let b = tx
            .insert(vec![
                p.quoted.set(high),
                p.reserved_price.set(low),
                p.booked.set(Some(off_high)),
                p.printed.set(Some(off_low)),
            ])
            .await?;
        tx.commit().await?;
        Ok::<_, Error>((a.id, b.id))
    };
    let check = async |(a, b): (Key<Prices>, Key<Prices>), complete: bool| {
        let mut tx = app.snapshot().await?;
        let first = tx.get(&rows, a).await?;
        let second = tx.get(&rows, b).await?;
        assert_eq!((first.quoted, first.reserved_price), (low, high));
        assert_eq!((second.quoted, second.reserved_price), (high, low));
        assert_eq!(
            (first.booked, first.printed),
            (complete.then_some(low), complete.then_some(high))
        );
        assert_eq!(
            (second.booked, second.printed),
            if complete {
                (Some(high), Some(low))
            } else {
                (Some(off_high), Some(off_low))
            }
        );
        tx.commit().await
    };
    let reconcile = async |key| {
        let mut tx = app.transaction().await?;
        tx.update(
            &rows,
            key,
            None,
            vec![p.booked.set(Some(high)), p.printed.set(Some(low))],
        )
        .await?;
        tx.commit().await
    };

    let live = seed().await?;
    let plan = |from, to| project.backfill(&Backfill::copy::<Prices>(from, to));
    for (from, to) in PAIRS {
        let job = plan(from, to)?;
        let status = project.backfill_progress(&job).await?;
        assert_eq!((status.pending, status.mismatched), (1, 1));
        assert_eq!(status.first_mismatch, Some(live.1.into()));
        assert!(matches!(
            project.backfill_step(&job, None, 3).await,
            Err(Error::Schema(_))
        ));
        assert_eq!(project.backfill_progress(&job).await?, status);
    }
    check(live, false).await?;
    reconcile(live.1).await?;
    for (from, to) in PAIRS {
        let job = plan(from, to)?;
        let first = project.backfill_resume(&job, to, 1).await?;
        assert_eq!(first.step.filled, 1);
        assert_eq!(first.step.next, Some(live.0.into()));
        let end = project.backfill_resume(&job, to, 2).await?;
        assert_eq!(end.step.filled, 0);
        assert!(end.is_complete());
    }
    check(live, true).await?;

    // A later historical run must keep the matching live rows, abort
    // on the new conflict, and fill only the new NULLs after repair.
    let old = seed().await?;
    let files = project.migrations();
    files.make_data(OP, 1)?.unwrap();
    let before = pool.migrate(files, "status").await?;
    for action in ["plan", "apply"] {
        assert!(
            matches!(pool.migrate(files, action).await, Err(Error::Schema(message))
            if message.contains("different value") && message.contains(&format!("row id {}", old.1)))
        );
        assert_eq!(pool.migrate(files, "status").await?, before);
    }
    check(old, false).await?;
    reconcile(old.1).await?;
    files.make_data(OP, 2)?.unwrap();
    pool.migrate(files, "apply").await?;
    check(old, true).await?;
    check(live, true).await
}

#[test]
fn reject_rescaling_and_allow_high_scale_native_cutover() -> Result<()> {
    type Fine = WideDecimal<38, 37>;
    #[derive(Model)]
    #[model(name = "archive.Fine", table = "archive_fine")]
    struct Stage {
        id: Key<Self>,
        value: Fine,
        #[column(native)]
        next: Option<Fine>,
        #[column(native)]
        other_scale: Option<WideDecimal<38, 38>>,
        #[column(native)]
        other_precision: Option<WideDecimal<37, 37>>,
    }
    #[derive(Model)]
    #[model(name = "archive.Fine", table = "archive_fine")]
    struct Required {
        id: Key<Self>,
        value: Fine,
        #[column(native)]
        next: Fine,
        #[column(native)]
        other_scale: Option<WideDecimal<38, 38>>,
        #[column(native)]
        other_precision: Option<WideDecimal<37, 37>>,
    }
    let root = tempfile::tempdir()?;
    let app = App::new("rates").model::<Stage>().project(root.path())?;
    let files = app.migrations();
    files.make()?;
    let copy = |to| app.backfill(&Backfill::copy::<Stage>("value", to));
    assert_eq!(copy("next")?.version(), 3);
    for to in ["other_scale", "other_precision"] {
        assert!(copy(to).is_err());
        let program = DataMigration::convert(OP, 1, Stage::NAME, "value", to);
        assert!(
            files
                .clone()
                .data_migration(program)
                .preview_data(OP, 1)
                .is_err()
        );
    }
    let required = App::new("rates").model::<Required>().project(root.path())?;
    required
        .migrations()
        .make_with(&[Upgrade::nullability::<Required>("next")])?
        .unwrap();
    Ok(())
}
