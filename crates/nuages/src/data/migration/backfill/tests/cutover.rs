//! Finish a staged online expansion. The previous version can still run
//! the last backfill ranges until the new history is actually installed.
use super::{Price, Seat, register};
use crate::{
    Project,
    db::{self, Pool},
    prelude::*,
};
use std::{fs, path::Path};

#[derive(Model)]
#[model(name = "online.Price", table = "bf_price")]
struct FinalPrice {
    id: Key<Self>,
    amount: i64,
    version: Revision,
    #[column(max_len = 20)]
    decimal_text: String,
}

#[derive(Model)]
#[model(name = "online.Seat", table = "bf_seat", index(quantity))]
struct FinalSeat {
    id: UuidKey<Self>,
    #[column(min = -9)]
    quantity: i64,
    #[column(min = -9)]
    replacement: i64,
    #[column(default = false)]
    approved: bool,
    #[column(default = "balcony")]
    section: String,
    #[column(default = -7)]
    priority: i64,
}

fn required(app: App) -> App {
    super::expressions::register(app.model::<FinalPrice>().model::<FinalSeat>())
}

fn changes<P: Model, S: Model>() -> [Upgrade; 5] {
    [
        Upgrade::nullability::<P>("decimal_text"),
        Upgrade::nullability::<S>("replacement"),
        Upgrade::nullability::<S>("approved"),
        Upgrade::nullability::<S>("section"),
        Upgrade::nullability::<S>("priority"),
    ]
}

#[test]
fn a_nullability_edit_cannot_change_other_rules_or_repurpose_a_key() -> Result<()> {
    use super::super::super::upgrade;

    #[derive(Model)]
    #[model(name = "online.Guard", table = "bf_guard", index(rank), unique(x, y), check(count >= 0))]
    struct Guard {
        id: Key<Self>,
        version: Revision,
        #[column(on_delete = Restrict)]
        price: Option<Ref<Price>>,
        #[column(unique)]
        code: Option<i64>,
        rank: Option<i64>,
        x: i64,
        y: Option<i64>,
        count: Option<i64>,
        day: Option<Date>,
        details: Option<JsonDocument>,
        #[column(default = false)]
        active: Option<bool>,
    }

    let dir = tempfile::tempdir()?;
    let before = Migrations::new(dir.path())
        .model::<Price>()
        .model::<Guard>()
        .schema()?;
    let changed = |field: &str| {
        let mut after = before.clone();
        let column = after
            .models
            .get_mut(Guard::NAME)
            .unwrap()
            .columns
            .iter_mut()
            .find(|c| c.name == field)
            .unwrap();
        column.nullable = !column.nullable;
        after
    };
    for field in [
        "id", "version", "price_id", "code", "rank", "y", "count", "details",
    ] {
        assert!(
            upgrade::requested(
                &before,
                &mut changed(field),
                &[Upgrade::nullability::<Guard>(field)]
            )
            .is_err(),
            "{field}"
        );
    }
    // Changing an unindexed date's nullability alone is now supported.
    upgrade::requested(
        &before,
        &mut changed("day"),
        &[Upgrade::nullability::<Guard>("day")],
    )?;
    let mut changed_type = changed("day");
    changed_type
        .models
        .get_mut(Guard::NAME)
        .unwrap()
        .columns
        .iter_mut()
        .find(|c| c.name == "day")
        .unwrap()
        .kind = Kind::UtcDateTime;
    assert!(
        upgrade::requested(
            &before,
            &mut changed_type,
            &[Upgrade::nullability::<Guard>("day")]
        )
        .is_err()
    );
    let request = || Upgrade::nullability::<Guard>("active");
    let mut after = changed("active");
    assert!(upgrade::requested(&before, &mut before.clone(), &[request()]).is_err());
    assert!(upgrade::requested(&before, &mut after, &[request(), request()]).is_err());
    let changes = upgrade::requested(&before, &mut after, &[request()])?;
    assert!(upgrade::replay(&before, &after, &changes)?);
    after
        .models
        .get_mut(Guard::NAME)
        .unwrap()
        .columns
        .iter_mut()
        .find(|c| c.name == "active")
        .unwrap()
        .default = Some(true);
    assert!(upgrade::replay(&before, &after, &changes).is_err());
    Ok(())
}

async fn blocked(pool: &Pool, history: &Migrations, column: &str, id: &str) -> Result<()> {
    let status = pool.migrate(history, "status").await?;
    for command in ["plan", "apply"] {
        let Err(Error::Schema(reason)) = pool.migrate(history, command).await else {
            panic!("expected a missing value diagnostic for {column}");
        };
        assert!(
            reason.contains(column) && reason.contains(&format!("id {id}")),
            "{reason}"
        );
    }
    assert_eq!(pool.migrate(history, "status").await?, status);
    Ok(())
}

pub(super) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
    old: &Project,
) -> Result<()> {
    // Author the next release separately. Both sets of models address the
    // same deployed database, but only the old one can reconcile the copy.
    let release = tempfile::tempdir()?;
    let next = required(base()).project(release.path())?;
    let history = next.migrations();
    let dir = release.path().join("migrations");
    fs::create_dir(&dir)?;
    for entry in fs::read_dir(root.join("migrations"))? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|ext| ext == "json") {
            fs::copy(entry.path(), dir.join(entry.file_name()))?;
        }
    }
    assert!(history.make().is_err());
    let file = history
        .make_with(&changes::<FinalPrice, FinalSeat>())?
        .unwrap();
    let recorded = fs::read(&file)?;

    // A final legacy write can invalidate a previously complete status.
    let first: i64 = db::query_scalar("SELECT MIN(id) FROM bf_price")
        .fetch_one(pool)
        .await?;
    let seat: String = db::query_scalar("SELECT id FROM bf_seat ORDER BY id LIMIT 1")
        .fetch_one(pool)
        .await?;
    db::query("UPDATE bf_price SET decimal_text=NULL WHERE id=?")
        .bind(first)
        .execute(pool)
        .await?;
    db::query("UPDATE bf_seat SET replacement=NULL WHERE id=?")
        .bind(&seat)
        .execute(pool)
        .await?;
    blocked(pool, history, "bf_price.decimal_text", &first.to_string()).await?;
    let text = old.backfill(&Backfill::copy::<Price>("amount", "decimal_text"))?;
    assert_eq!(old.backfill_step(&text, None, 1).await?.filled, 1);
    assert!(old.backfill_status(&text).await?.is_complete());

    // A later table must block the first ALTER, including on MySQL.
    blocked(pool, history, "bf_seat.replacement", &seat).await?;
    let quantity = old.backfill(&Backfill::copy::<Seat>("quantity", "replacement"))?;
    assert_eq!(old.backfill_step(&quantity, None, 1).await?.filled, 1);
    assert!(old.backfill_status(&quantity).await?.is_complete());
    db::query("UPDATE bf_seat SET approved=NULL WHERE id=?")
        .bind(&seat)
        .execute(pool)
        .await?;
    blocked(pool, history, "bf_seat.approved", &seat).await?;
    // A default applies to omitted future inserts. It must not silently
    // overwrite the earlier explicit NULL when making this field required.
    db::query("UPDATE bf_seat SET approved=1 WHERE id=? AND approved IS NULL")
        .bind(&seat)
        .execute(pool)
        .await?;
    db::query("INSERT INTO bf_price(amount,decimal_text) VALUES (3,'3')")
        .execute(pool)
        .await?;
    let retired: i64 = db::query_scalar("SELECT MAX(id) FROM bf_price")
        .fetch_one(pool)
        .await?;
    db::query("DELETE FROM bf_price WHERE id=?")
        .bind(retired)
        .execute(pool)
        .await?;

    let deployed = root.join("migrations").join(file.file_name().unwrap());
    fs::copy(&file, &deployed)?;
    let installed = required(base()).project(root)?;
    let history = installed.migrations();
    assert!(
        installed
            .migration_command("plan")
            .await?
            .contains("IS NULL")
    );
    #[cfg(any(feature = "mysql", feature = "postgres"))]
    if pool.dialect() != db::Dialect::Sqlite {
        super::super::super::server::tests::interrupt_nullability(pool, history).await?;
    }
    #[cfg(feature = "mysql")]
    if pool.dialect() == db::Dialect::MySql {
        // The text column is already NOT NULL, but its journal update was
        // lost. A new gap in the second table must prevent further progress.
        db::query("UPDATE bf_seat SET replacement=NULL WHERE id=?")
            .bind(&seat)
            .execute(pool)
            .await?;
        blocked(pool, history, "bf_seat.replacement", &seat).await?;
        db::query("UPDATE bf_seat SET replacement=quantity WHERE id=?")
            .bind(&seat)
            .execute(pool)
            .await?;
    }
    installed.migration_command("apply").await?;
    installed.migration_command("apply").await?;
    assert!(installed.migration_command("revert").await.is_err());
    assert!(history.make()?.is_none());
    assert_eq!(fs::read(deployed)?, recorded);
    assert!(old.backfill_step(&text, None, 1).await.is_err());
    assert!(old.backfill_resume(&quantity, "seats", 1).await.is_err());
    verify_required(pool, &installed, retired, &seat).await?;

    // Relaxation is another explicit forward edit, never an inferred revert.
    let relaxed = register(base()).project(root)?;
    verify_relaxed(&relaxed, first).await
}

async fn verify_relaxed(relaxed: &Project, first: i64) -> Result<()> {
    relaxed.migrations().make_with(&changes::<Price, Seat>())?;
    relaxed.migration_command("apply").await?;
    let app = relaxed.start().await?;
    let mut tx = app.transaction().await?;
    let previous = tx
        .get(
            &QuerySet::<Price>::new(Filter::all()),
            Key::<Price>::new(first)?,
        )
        .await?;
    assert_eq!(previous.decimal_text, Some(previous.amount.to_string()));
    let created = tx.insert(vec![Price::AMOUNT.set(0)]).await?;
    assert!(created.decimal_text.is_none());
    let optional = tx
        .insert(vec![Seat::QUANTITY.set(9), Seat::APPROVED.set(None)])
        .await?;
    assert!(optional.approved.is_none() && optional.replacement.is_none());
    let defaulted = tx.insert(vec![Seat::QUANTITY.set(9)]).await?;
    assert_eq!(defaulted.approved, Some(false));
    assert_eq!(defaulted.section.as_deref(), Some("balcony"));
    assert_eq!(defaulted.priority, Some(-7));
    tx.rollback().await?;
    app.close().await;
    Ok(())
}

async fn verify_required(pool: &Pool, project: &Project, retired: i64, seat: &str) -> Result<()> {
    for sql in [
        "UPDATE bf_price SET decimal_text=NULL",
        "UPDATE bf_price SET decimal_text='123456789012345678901'",
        "UPDATE bf_seat SET approved=NULL",
        "UPDATE bf_seat SET approved=2",
        "UPDATE bf_seat SET replacement=NULL",
        "UPDATE bf_seat SET replacement=-10",
    ] {
        assert!(db::query(sql).execute(pool).await.is_err());
    }
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let prices = tx.all(&QuerySet::<FinalPrice>::new(Filter::all())).await?;
    assert_eq!(prices.len(), 4);
    for row in prices {
        assert_eq!(row.decimal_text, row.amount.to_string());
        assert_eq!(row.version, Revision::INITIAL);
    }
    let seats = tx.all(&QuerySet::<FinalSeat>::new(Filter::all())).await?;
    assert_eq!(seats.len(), 2);
    assert_eq!(seats[0].id.to_string(), seat);
    assert!(seats[0].approved && !seats[1].approved);
    assert!(seats.iter().all(|s| s.quantity == 7 && s.replacement == 7));
    let next = tx
        .insert(vec![
            FinalPrice::AMOUNT.set(1),
            FinalPrice::DECIMAL_TEXT.set("1".into()),
        ])
        .await?;
    assert!(next.id.get() > retired);
    let defaulted = tx
        .insert(vec![
            FinalSeat::QUANTITY.set(0),
            FinalSeat::REPLACEMENT.set(0),
        ])
        .await?;
    assert!(!defaulted.approved);
    assert_eq!(defaulted.section, "balcony");
    assert_eq!(defaulted.priority, -7);
    tx.rollback().await?;
    app.close().await;
    Ok(())
}
