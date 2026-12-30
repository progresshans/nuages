//! Public project operations against the same persisted history and real
//! application writes. Raw fixture SQL represents older and newer writers.

use crate::{
    Project,
    db::{self, Dialect, Pool},
    prelude::*,
};
use std::path::Path;

mod cutover;
mod expressions;

#[derive(Model)]
#[model(name = "online.Price", table = "bf_price")]
struct Original {
    id: Key<Self>,
    amount: i64,
    version: Revision,
}

#[derive(Model)]
#[model(name = "online.Price", table = "bf_price")]
struct Price {
    id: Key<Self>,
    amount: i64,
    version: Revision,
    #[column(max_len = 20)]
    decimal_text: Option<String>,
}

#[derive(Model)]
#[model(name = "online.Seat", table = "bf_seat", index(quantity))]
struct Seat {
    id: UuidKey<Self>,
    #[column(min = -9)]
    quantity: i64,
    #[column(min = -9)]
    replacement: Option<i64>,
    #[column(default = false)]
    approved: Option<bool>,
    #[column(default = "balcony")]
    section: Option<String>,
    #[column(default = -7)]
    priority: Option<i64>,
}

pub(in crate::data::migration) fn register(app: App) -> App {
    expressions::register(app.model::<Price>().model::<Seat>())
}

#[test]
fn planning_is_bound_to_the_registered_model_and_private_compatible_targets() -> Result<()> {
    #[derive(Model)]
    #[model(name="online.Guarded",table="bf_guarded",audit=Required)]
    #[schema(fields(id, amount, public_copy))]
    struct Guarded {
        id: Key<Self>,
        amount: i64,
        units: i64,
        public_copy: Option<i64>,
        private_copy: Option<i64>,
        #[column(max_len = 19)]
        too_short: Option<String>,
        #[column(min = 0)]
        narrower: Option<i64>,
        #[column(unique)]
        unique_copy: Option<i64>,
    }
    let dir = tempfile::tempdir()?;
    let project = register(App::new("online"))
        .model::<Guarded>()
        .project(dir.path())?;
    let copy = |to| Backfill::copy::<Guarded>("amount", to);
    assert!(project.backfill(&copy("private_copy")).is_err());
    project.migrations().make()?;
    let plan = project.backfill(&copy("private_copy"))?;
    assert_eq!(plan.version(), 1);
    let product = project.backfill(&Backfill::product::<Guarded>(
        "amount",
        "units",
        "private_copy",
    ))?;
    let sum = project.backfill(&Backfill::sum::<Guarded>("amount", "units", "private_copy"))?;
    assert_eq!(product.version(), 2);
    assert_eq!(sum.version(), 2);
    assert_ne!(product.fingerprint(), sum.fingerprint());
    assert_ne!(plan.fingerprint(), sum.fingerprint());
    assert_eq!(
        sum.fingerprint(),
        project
            .backfill(&Backfill::named_sum(
                Guarded::NAME,
                "amount",
                "units",
                "private_copy"
            ))?
            .fingerprint()
    );
    for invalid in [
        Backfill::sum::<Guarded>("amount", "units", "public_copy"),
        Backfill::sum::<Guarded>("amount", "amount", "private_copy"),
        Backfill::product::<Guarded>("amount", "missing", "private_copy"),
        Backfill::sum::<Guarded>("amount", "units", "too_short"),
        Backfill::product::<Guarded>("amount", "units", "unique_copy"),
        Backfill::sum::<Guarded>("amount", "units", "units"),
        Backfill::product::<Guarded>("amount", "id", "private_copy"),
        Backfill::sum::<Guarded>("amount", "narrower", "private_copy"),
    ] {
        assert!(matches!(project.backfill(&invalid), Err(Error::Schema(_))));
    }
    assert_eq!(
        plan.fingerprint(),
        project
            .backfill(&Backfill::named("online.Guarded", "amount", "private_copy"))?
            .fingerprint()
    );
    for field in [
        "id",
        "amount",
        "missing",
        "public_copy",
        "too_short",
        "narrower",
        "unique_copy",
    ] {
        assert!(project.backfill(&copy(field)).is_err(), "{field}");
    }
    assert!(
        project
            .backfill(&Backfill::copy::<Original>("amount", "decimal_text"))
            .is_err()
    );
    assert!(
        project
            .backfill(&Backfill::copy::<Price>("id", "decimal_text"))
            .is_err()
    );
    assert!(
        project
            .backfill(&Backfill::copy::<Price>("amount", "version"))
            .is_err()
    );
    assert!(
        project
            .backfill(&Backfill::copy::<Seat>("replacement", "quantity"))
            .is_err()
    );
    assert!(!project.database_path().is_some_and(|path| path.exists()));
    Ok(())
}

pub(in crate::data::migration) async fn exercise(
    pool: &Pool,
    base: &impl Fn() -> App,
    root: &Path,
) -> Result<()> {
    let previous = base().model::<Original>().project(root)?;
    previous.migrations().make()?;
    previous.migration_command("apply").await?;
    let app = previous.start().await?;
    let mut tx = app.transaction().await?;
    for n in [i64::MIN, 42, 0, i64::MAX] {
        tx.insert(vec![Original::AMOUNT.set(n)]).await?;
    }
    tx.commit().await?;
    app.close().await;

    let current = || register(base()).project(root);
    let project = current()?;
    let file = project.migrations().make()?.unwrap();
    let request = Backfill::copy::<Price>("amount", "decimal_text");
    let plan = project.backfill(&request)?;
    assert!(project.backfill_step(&plan, None, 1).await.is_err());
    project.migration_command("apply").await?;
    assert_eq!(project.backfill_status(&plan).await?.pending, 4);
    assert!(project.backfill_step(&plan, None, 0).await.is_err());

    // A plan cannot be silently rebound when a migration file changes,
    // even if the storage definitions in the JSON remain identical.
    let bytes = std::fs::read(&file)?;
    let mut changed = bytes.clone();
    changed.push(b' ');
    std::fs::write(&file, changed)?;
    let altered = project.backfill(&request)?;
    assert_ne!(plan.fingerprint(), altered.fingerprint());
    assert!(project.backfill_step(&plan, None, 1).await.is_err());
    assert!(project.backfill_status(&altered).await.is_err());
    std::fs::write(file, bytes)?;

    db::query("CREATE INDEX bf_unexpected ON bf_price(amount)")
        .execute(pool)
        .await?;
    assert!(project.backfill_step(&plan, None, 1).await.is_err());
    db::query(if pool.dialect() == Dialect::MySql {
        "DROP INDEX bf_unexpected ON bf_price"
    } else {
        "DROP INDEX bf_unexpected"
    })
    .execute(pool)
    .await?;
    let first = project.backfill_step(&plan, None, 1).await?;
    assert_eq!((first.scanned, first.filled), (1, 1));
    let key = first.next.unwrap();
    let saved = plan.fingerprint().to_owned();
    drop(project);

    let project = current()?;
    let plan = project.backfill(&Backfill::named("online.Price", "amount", "decimal_text"))?;
    assert_eq!(saved, plan.fingerprint());
    assert_eq!(project.backfill_step(&plan, None, 1).await?.filled, 0);

    // One writer fills its target correctly and another has conflicting
    // non-null text. Even an earlier NULL in this chunk must be rolled back.
    db::query("UPDATE bf_price SET amount=40,decimal_text='40' WHERE amount=42")
        .execute(pool)
        .await?;
    db::query("UPDATE bf_price SET decimal_text='-1' WHERE amount=?")
        .bind(i64::MAX)
        .execute(pool)
        .await?;
    let last: i64 = db::query_scalar("SELECT MAX(id) FROM bf_price")
        .fetch_one(pool)
        .await?;
    assert!(matches!(
        project.backfill_step(&plan, Some(key), 3).await,
        Err(Error::Schema(_))
    ));
    let status = project.backfill_status(&plan).await?;
    assert_eq!(status.pending, 1);
    assert_eq!(status.first_mismatch.unwrap(), last);
    assert!(!status.is_complete());
    let conflict: String = db::query_scalar("SELECT decimal_text FROM bf_price WHERE id=?")
        .bind(last)
        .fetch_one(pool)
        .await?;
    assert_eq!(conflict, "-1");
    db::query("UPDATE bf_price SET decimal_text=NULL WHERE id=?")
        .bind(last)
        .execute(pool)
        .await?;
    let (left, right) = tokio::join!(
        project.backfill_step(&plan, Some(key), 4),
        project.backfill_step(&plan, Some(key), 4),
    );
    let (left, right) = (left?, right?);
    assert_eq!(left.filled + right.filled, 2);
    assert!(left.next.is_none() && right.next.is_none());
    assert!(project.backfill_status(&plan).await?.is_complete());

    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let all = QuerySet::<Price>::new(Filter::all());
    let rows = tx.all(&all).await?;
    assert_eq!(rows.len(), 4);
    for (price, n) in rows.iter().zip([i64::MIN, 40, 0, i64::MAX]) {
        assert_eq!(price.amount, n);
        assert_eq!(price.decimal_text, Some(n.to_string()));
        assert_eq!(price.version, Revision::INITIAL);
    }
    tx.rollback().await?;
    app.close().await;

    // An old writer can still edit a row behind the cursor. A complete
    // range traversal is not a claim that both columns still agree.
    db::query("UPDATE bf_price SET amount=3 WHERE amount=?")
        .bind(i64::MIN)
        .execute(pool)
        .await?;
    let changed = project.backfill_status(&plan).await?;
    assert_eq!(changed.pending, 0);
    assert_eq!(changed.first_mismatch, Some(key));
    assert!(!changed.is_complete());
    assert!(project.backfill_step(&plan, None, 1).await.is_err());
    // A numerically equal but noncanonical decimal spelling is a conflict.
    db::query("UPDATE bf_price SET decimal_text='03' WHERE amount=3")
        .execute(pool)
        .await?;
    assert_eq!(
        project.backfill_status(&plan).await?.first_mismatch,
        Some(key)
    );
    db::query("UPDATE bf_price SET decimal_text='3' WHERE amount=3")
        .execute(pool)
        .await?;
    assert!(project.backfill_status(&plan).await?.is_complete());
    uuid_pass(pool, &project, key).await?;
    // Keep the independent product and sum scenarios at the same depth.
    // Nesting both retains a large debug future while opening a MySQL pool.
    expressions::products(pool, &project).await?;
    expressions::sums(pool, &project).await?;
    cutover::exercise(pool, base, root, &project).await
}

async fn uuid_pass(pool: &Pool, project: &Project, integer: ObjectId) -> Result<()> {
    let early = "02cf4961-7210-4e29-b6d6-baeacae9c7a7";
    let high = "ffa5b376-db0e-44dc-ae37-c444f81e212e";
    let plan = project.backfill(&Backfill::copy::<Seat>("quantity", "replacement"))?;
    assert!(
        project
            .backfill_step(&plan, Some(integer), 1)
            .await
            .is_err()
    );
    let add = |key: &str| db::query("INSERT INTO bf_seat(id,quantity) VALUES (?,7)").bind(key);
    add(high).execute(pool).await?;
    let first = project.backfill_step(&plan, None, 1).await?;
    assert_eq!(first.next.unwrap().to_string(), high);
    let checkpoint = "seats";
    let same = project.backfill_resume(&plan, checkpoint, 1).await?;
    assert_eq!(
        same.step,
        BackfillStep {
            scanned: 1,
            filled: 0,
            next: first.next
        }
    );
    assert!(!same.is_complete() && same.progress.is_none());
    let other = project.backfill(&Backfill::copy::<Price>("amount", "decimal_text"))?;
    assert!(
        project
            .backfill_resume(&other, checkpoint, 1)
            .await
            .is_err()
    );
    add(early).execute(pool).await?;
    let end = project.backfill_step(&plan, first.next, 1).await?;
    assert!(end.next.is_none());
    assert_eq!(project.backfill_status(&plan).await?.pending, 1);
    let observed = project.backfill_resume(&plan, checkpoint, 1).await?;
    assert!(!observed.is_complete());
    let pending = observed.progress.unwrap();
    assert_eq!((pending.total, pending.matched, pending.pending), (2, 1, 1));
    let resumed = project.backfill_resume(&plan, checkpoint, 3).await?;
    assert_eq!((resumed.pass, resumed.step.filled), (2, 1));
    assert!(resumed.is_complete());
    assert_eq!(project.backfill_step(&plan, None, 3).await?.filled, 0);
    db::query("UPDATE bf_seat SET replacement=8 WHERE id=?")
        .bind(early)
        .execute(pool)
        .await?;
    let first = project
        .backfill_status(&plan)
        .await?
        .first_mismatch
        .unwrap();
    assert_eq!(first.to_string(), early);
    let stale = project.backfill_resume(&plan, checkpoint, 2).await?;
    assert!(!stale.is_complete());
    let status = stale.progress.unwrap();
    assert_eq!((status.first_mismatch, status.mismatched), (Some(first), 1));
    assert_eq!((status.pending, status.matched), (0, 1));
    let Err(Error::Schema(message)) = project.backfill_step(&plan, None, 3).await else {
        panic!("expected divergent UUID row")
    };
    assert!(message.contains(early));
    db::query("UPDATE bf_seat SET replacement=7 WHERE id=?")
        .bind(early)
        .execute(pool)
        .await?;
    assert!(project.backfill_status(&plan).await?.is_complete());
    let repeated = project.backfill_resume(&plan, checkpoint, 1).await?;
    assert!(repeated.is_complete());
    assert_eq!((repeated.step.scanned, repeated.step.filled), (0, 0));
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn resumable_backfill_checks_the_installed_database_and_all_rows() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = db::Database::sqlite()
        .connect(root.path(), 2, db::Open::Apply)
        .await?;
    exercise(&pool, &|| App::new("online"), root.path()).await?;
    let project = register(App::new("online")).project(root.path())?;
    // The same forward-only transitions must replay on an empty database.
    use sqlx::Connection;
    let mut empty = sqlx::SqliteConnection::connect("sqlite::memory:").await?;
    project.migrations().apply(&mut empty).await?;
    project.migrations().check(&mut empty).await?;
    // Force more than one bound IN list in a single operator step. The
    // final row conflicts, so the first window must also be rolled back.
    let plan = project.backfill(&Backfill::copy::<Price>("amount", "decimal_text"))?;
    db::query(
        "WITH RECURSIVE amounts(n) AS (
           VALUES(0) UNION ALL SELECT n+1 FROM amounts WHERE n < ?
         )
         INSERT INTO bf_price(amount,decimal_text)
         SELECT n, CASE WHEN n = ? THEN 'conflict' END FROM amounts ORDER BY n",
    )
    .bind(i64::from(super::WINDOW))
    .bind(i64::from(super::WINDOW))
    .execute(&pool)
    .await?;
    let before = project.backfill_status(&plan).await?;
    assert_eq!(before.pending, u64::from(super::WINDOW));
    assert!(before.first_mismatch.is_some());
    assert!(matches!(
        project.backfill_step(&plan, None, super::WINDOW * 2).await,
        Err(Error::Schema(ref message)) if message.contains(&before.first_mismatch.unwrap().to_string())
    ));
    assert_eq!(project.backfill_status(&plan).await?, before);
    expressions::late_overflow(&pool, &project).await?;
    pool.close().await;
    Ok(())
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn checkpoint_is_local_exclusive_and_bound_to_the_database() -> Result<()> {
    use std::fs;
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let setup = |path: &Path| App::new("Checkpoint").model::<Price>().project(path);
    let a = setup(first.path())?;
    let b = setup(second.path())?;
    let request = Backfill::copy::<Price>("amount", "decimal_text");
    for project in [&a, &b] {
        project.migrations().make()?;
        project.migration_command("apply").await?;
    }
    let plan = a.backfill(&request)?;
    assert_eq!(plan, b.backfill(&request)?);
    assert!(a.backfill_resume(&plan, "prices", 2).await?.is_complete());
    let state = first.path().join(".local/backfills");
    let path = state.join("prices.json");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(state.join("prices.lock"))?;
    lock.try_lock().unwrap();
    assert!(matches!(
        a.backfill_resume(&plan, "prices", 2).await,
        Err(Error::Unavailable)
    ));
    drop(lock);
    let other = second.path().join(".local/backfills");
    fs::create_dir(&other)?;
    fs::copy(&path, other.join("prices.json"))?;
    assert!(matches!(
        b.backfill_resume(&plan, "prices", 2).await,
        Err(Error::Schema(ref msg)) if msg.contains("checkpoint")
    ));
    fs::write(&path, b"{")?;
    assert!(a.backfill_resume(&plan, "prices", 2).await.is_err());
    assert_eq!(fs::read(path)?, b"{");
    Ok(())
}
