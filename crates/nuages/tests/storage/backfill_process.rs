//! Opt-in crash drill on a disposable database. Each worker is a new
//! invocation of this same test binary, never a second Cargo build.
use nuages::{Project, prelude::*};
use std::{
    env, fs,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const WORKER: &str = "NUAGES_BACKFILL_TEST_WORKER";
const NAME: &str = "quote-totals";
const INVALID: Error = Error::Invalid("use ./db test with a disposable database");

#[derive(Model)]
#[model(name = "orders.Quote", table = "restart_quote")]
struct Quote {
    id: Key<Self>,
    price: i64,
    units: i64,
    total: Option<i64>,
}

fn project(root: &Path, url: &str) -> Result<Project> {
    App::new("Backfill")
        .model::<Quote>()
        .database_url(url)
        .project(root)
}

fn plan(project: &Project) -> Result<BackfillPlan> {
    project.backfill(&Backfill::product::<Quote>("price", "units", "total"))
}

async fn rows(project: &Project) -> Result<Vec<Quote>> {
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let all = tx.all(&Quote::query().order_by(|q| q.id.asc())).await?;
    tx.rollback().await?;
    app.close().await;
    Ok(all)
}

// Only the parent may create the database. A SQLite child must reopen
// exactly the existing file in the helper's validated temporary directory.
fn reopen(root: &Path) -> Result<Project> {
    if root.parent() != Some(env::temp_dir().canonicalize()?.as_path()) {
        return Err(INVALID);
    }
    if env::var("NUAGES_TEST_ENGINE").as_deref() != Ok("sqlite") {
        return project(root, &super::isolated::database_url()?);
    }
    let url = env::var("DATABASE_URL").map_err(|_| INVALID)?;
    let project = project(root, &url)?;
    let file = project.database_path().ok_or(INVALID)?;
    if !file.symlink_metadata()?.is_file() || file.canonicalize()? != root.join("test.sqlite3") {
        return Err(INVALID);
    }
    Ok(project)
}

async fn worker(mode: &str) -> Result<()> {
    let root = env::current_dir()?;
    let project = reopen(&root)?;
    let plan = plan(&project)?;
    match mode {
        "commit" => {
            let first = project.backfill_resume(&plan, NAME, 1).await?;
            assert_eq!((first.pass, first.step.filled), (1, 1));
            assert!(!first.is_complete());
        }
        "gap" => {
            // Commit through the same public step API used by resume, then
            // stop before publishing a replacement for the previous cursor.
            let first = rows(&project).await?[0].id.object_id();
            let step = project.backfill_step(&plan, Some(first), 1).await?;
            assert_eq!(step.filled, 1);
        }
        "replay" => {
            let second = rows(&project).await?[1].id.object_id();
            let replay = project.backfill_resume(&plan, NAME, 1).await?;
            assert_eq!((replay.step.scanned, replay.step.filled), (1, 0));
            assert_eq!(replay.step.next, Some(second));
            return Ok(());
        }
        "reconcile" => {
            let first = rows(&project).await?[0].id.object_id();
            let result = project.backfill_resume(&plan, NAME, 10).await?;
            assert!(!result.is_complete());
            let seen = result.progress.unwrap();
            assert_eq!((seen.total, seen.matched, seen.pending), (5, 4, 0));
            assert_eq!((seen.mismatched, seen.first_mismatch), (1, Some(first)));
            return Ok(());
        }
        "finish" => {
            let result = project.backfill_resume(&plan, NAME, 10).await?;
            assert!(result.is_complete());
            assert_eq!((result.pass, result.step.filled), (2, 1));
            return Ok(());
        }
        _ => return Err(INVALID),
    }
    // The parent sends SIGKILL only after this process has observed commit.
    fs::write(root.join(mode), b"ready")?;
    std::thread::sleep(Duration::from_secs(60));
    Err(Error::Timeout)
}

fn launch(root: &Path, mode: &str, interrupt: bool) -> Result<()> {
    let mut child = Command::new(env::current_exe()?)
        .current_dir(root)
        .args(["--ignored", "--exact", "backfill_process::kill_and_resume"])
        .env(WORKER, mode)
        .spawn()?;
    if interrupt {
        let start = Instant::now();
        while !root.join(mode).is_file() {
            if child.try_wait()?.is_some() {
                return Err(Error::Internal);
            }
            if start.elapsed() > Duration::from_secs(45) {
                let _ = child.kill();
                child.wait()?;
                return Err(Error::Timeout);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        child.kill()?;
        assert_eq!(child.wait()?.signal(), Some(9));
        println!("SIGKILL after {mode}");
    } else {
        assert!(child.wait()?.success(), "{mode}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "run ./db test ENGINE -- env NUAGES_TEST_ENGINE=ENGINE STORAGE_BINARY --ignored --exact backfill_process::kill_and_resume --nocapture"]
async fn kill_and_resume() -> Result<()> {
    if let Ok(mode) = env::var(WORKER) {
        return worker(&mode).await;
    }
    let url = super::isolated::database_url()?;
    let temp = tempfile::tempdir()?;
    let root = project(temp.path(), &url)?
        .database_path()
        .and_then(|f| f.parent().map(Path::to_owned))
        .unwrap_or_else(|| temp.path().to_owned())
        .canonicalize()?;
    let project = project(&root, &url)?;
    project.migrations().make()?;
    project.migration_command("apply").await?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    for units in 1..=3 {
        tx.insert(vec![Quote::PRICE.set(10 * units), Quote::UNITS.set(units)])
            .await?;
    }
    tx.commit().await?;
    app.close().await;
    let plan = plan(&project)?;
    launch(&root, "commit", true)?;
    let saved = root.join(".local/backfills/quote-totals.json");
    let cursor = fs::read(&saved)?;
    assert_eq!(project.backfill_progress(&plan).await?.matched, 1);
    launch(&root, "gap", true)?;
    assert_eq!(project.backfill_progress(&plan).await?.matched, 2);
    assert_eq!(fs::read(&saved)?, cursor);
    let wrong = project.backfill(&Backfill::sum::<Quote>("price", "units", "total"))?;
    assert!(
        matches!(project.backfill_resume(&wrong, NAME, 4).await, Err(Error::Schema(ref message)) if message.contains("checkpoint"))
    );
    assert_eq!(fs::read(saved)?, cursor);
    launch(&root, "replay", false)?;

    // One old writer changes a source behind the cursor. Two other writers
    // insert a missing destination and an already matching value.
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    let first = Quote::filter(|q| q.units.eq(1));
    assert_eq!(
        tx.update_where(&first, vec![Quote::PRICE.set(11)]).await?,
        1
    );
    tx.insert(vec![Quote::PRICE.set(40), Quote::UNITS.set(4)])
        .await?;
    tx.insert(vec![
        Quote::PRICE.set(50),
        Quote::UNITS.set(5),
        Quote::TOTAL.set(Some(250)),
    ])
    .await?;
    tx.commit().await?;
    app.close().await;
    launch(&root, "reconcile", false)?;
    let app = project.start().await?;
    let mut tx = app.transaction().await?;
    assert_eq!(tx.one(&first).await?.total, Some(10));
    // The operator explicitly authorizes a repair of this one stale target.
    assert_eq!(
        tx.update_where(&first, vec![Quote::TOTAL.set(None)])
            .await?,
        1
    );
    tx.commit().await?;
    app.close().await;
    launch(&root, "finish", false)?;
    let again = project.backfill_resume(&plan, NAME, 1).await?;
    assert!(again.is_complete());
    assert_eq!((again.step.scanned, again.step.filled), (0, 0));
    let rows = rows(&project).await?;
    assert_eq!(
        rows.iter().map(|r| r.total).collect::<Vec<_>>(),
        [Some(11), Some(40), Some(90), Some(160), Some(250)]
    );
    assert!(rows.iter().all(|r| r.total == r.price.checked_mul(r.units)));
    println!("Recovered both commits, replayed the saved cursor, reconciled all five rows");
    Ok(())
}
