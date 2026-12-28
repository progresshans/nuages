//! A temporary table identifies the actual SQLite connection across borrows.
use super::*;
use crate::{
    data::Transaction,
    db::{query, query_scalar},
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

async fn open(size: u32) -> Result<(tempfile::TempDir, Pool)> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join(".local"))?;
    let pool = Database::sqlite()
        .connect(root.path(), size, Open::Apply)
        .await?;
    query("CREATE TABLE sample (id INTEGER PRIMARY KEY)")
        .execute(&pool)
        .await?;
    Ok((root, pool))
}

fn stopped<T>(result: std::result::Result<T, impl Into<Error>>) -> Error {
    match result {
        Ok(_) => panic!("operation completed despite cancellation"),
        Err(e) => e.into(),
    }
}

#[tokio::test]
async fn one_budget_covers_pool_wait_and_begin_immediate() -> Result<()> {
    let (_root, pool) = open(2).await?;
    let writer = pool.begin_write().await?;
    let spare = pool.acquire().await?;
    let cancel = Deadline::cancellable();
    let (waiting, _) = tokio::join!(pool.begin_with(TxMode::Read, Some(&cancel)), async {
        tokio::task::yield_now().await;
        cancel.cancel();
    });
    assert!(matches!(stopped(waiting), Error::Cancelled));
    drop(spare);
    let limit = Deadline::after(Duration::from_millis(50))?;
    // The pool has a slot again, but the first writer still holds SQLite's
    // lock. Its normal busy timeout is much longer than this budget.
    let blocked = pool.begin_with(TxMode::Write, Some(&limit)).await;
    writer.rollback().await?;
    assert!(matches!(stopped(blocked), Error::Timeout));
    pool.begin_write().await?.rollback().await?;
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn dropping_a_live_cursor_discards_its_lease_without_waiting_for_tx_drop() -> Result<()> {
    let (_root, pool) = open(1).await?;
    let limit = Deadline::cancellable();
    let mut tx = pool.begin_with(TxMode::Write, Some(&limit)).await?;
    query("CREATE TEMP TABLE marker (id INTEGER)")
        .execute(&mut tx)
        .await?;
    tx.commit().await?;
    let mut tx = pool.begin_with(TxMode::Write, Some(&limit)).await?;
    let tag = "SELECT COUNT(*) FROM sqlite_temp_master WHERE name='marker'";
    assert_eq!(query_scalar::<i64>(tag).fetch_one(&mut tx).await?, 1);
    query("INSERT INTO sample VALUES (42)")
        .execute(&mut tx)
        .await?;
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut signal = Some(started);
    let cursor = query("SELECT id FROM sample").stream(&mut tx, Ok, |_| {
        signal.take().unwrap().send(()).unwrap();
        std::future::pending::<Result<()>>()
    });
    tokio::select! {
        result = cursor => panic!("unexpected cursor completion: {result:?}"),
        result = ready => result.unwrap(),
    }
    limit.check()?;
    // Retain the stopped Tx while taking the only pool slot again. The new
    // lease must have neither the old session marker nor its uncommitted row.
    let mut replacement = pool.acquire().await?;
    assert_eq!(
        query_scalar::<i64>(tag).fetch_one(&mut replacement).await?,
        0
    );
    assert_eq!(
        query_scalar::<i64>("SELECT COUNT(*) FROM sample")
            .fetch_one(&mut replacement)
            .await?,
        0
    );
    assert!(matches!(stopped(tx.commit().await), Error::Cancelled));
    drop(replacement);
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn a_cancelled_write_cannot_be_committed_later() -> Result<()> {
    let (_root, pool) = open(1).await?;
    let limit = Deadline::cancellable();
    let mut tx = pool.begin_with(TxMode::Write, Some(&limit)).await?;
    // Signal from the SQLite thread while the statement is executing.
    tx.sqlite()
        .lock_handle()
        .await?
        .set_update_hook(move |_| limit.cancel());
    let write = query("INSERT INTO sample VALUES (1)")
        .execute(&mut tx)
        .await;
    assert!(matches!(stopped(write), Error::Cancelled));
    assert!(matches!(stopped(tx.commit().await), Error::Cancelled));
    assert_eq!(
        query_scalar::<i64>("SELECT COUNT(*) FROM sample")
            .fetch_one(&pool)
            .await?,
        0
    );
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn timeout_in_the_visitor_stops_before_the_next_row() -> Result<()> {
    let (_root, pool) = open(1).await?;
    let limit = Deadline::after(Duration::from_millis(250))?;
    let mut tx = pool.begin_with(TxMode::Read, Some(&limit)).await?;
    let mut count = 0;
    let result = query("SELECT 1 UNION ALL SELECT 2")
        .stream(&mut tx, Ok, |_| {
            count += 1;
            std::future::pending::<Result<()>>()
        })
        .await;
    assert!(matches!(result, Err(Error::Timeout)));
    assert_eq!(count, 1);
    limit.cancel();
    assert!(matches!(tx.check_deadline(), Err(Stop::Timeout)));
    assert!(matches!(stopped(tx.commit().await), Error::Timeout));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn expiry_before_a_callback_frees_the_only_slot_and_stays_a_timeout() -> Result<()> {
    let (_root, pool) = open(1).await?;
    let limit = Deadline::after(Duration::from_millis(250))?;
    let mut tx = Transaction::begin(&pool, Default::default(), TxMode::Write, Some(&limit)).await?;
    query("INSERT INTO sample VALUES (42)")
        .execute(tx.connection_mut())
        .await?;
    assert!(matches!(
        limit.wait(std::future::pending::<()>()).await,
        Err(Stop::Timeout)
    ));
    assert!(matches!(tx.after_commit(|| {}), Err(Error::Timeout)));
    limit.cancel();
    let child = tx.savepoint(async |_| Ok(())).await;
    assert!(matches!(child, Err(Error::Timeout)));
    let mut replacement = tokio::time::timeout(Duration::from_secs(5), pool.begin_write())
        .await
        .expect("expired transaction retained its slot")?;
    assert_eq!(
        query_scalar::<i64>("SELECT COUNT(*) FROM sample")
            .fetch_one(&mut replacement)
            .await?,
        0
    );
    replacement.rollback().await?;
    assert!(matches!(tx.commit().await, Err(Error::Timeout)));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn cancellation_during_commit_is_unknown_and_never_fires_hooks_or_retries() -> Result<()> {
    let (_root, pool) = open(1).await?;
    let limit = Deadline::cancellable();
    let mut tx = Transaction::begin(&pool, Default::default(), TxMode::Write, Some(&limit)).await?;
    query("INSERT INTO sample VALUES (1)")
        .execute(tx.connection_mut())
        .await?;
    let ran = Arc::new(AtomicBool::new(false));
    let seen = ran.clone();
    tx.after_commit(move || seen.store(true, Ordering::SeqCst))?;
    // SQLite's worker has reached COMMIT. Hold its acknowledgement until
    // cancellation has won the race on the runtime thread.
    let (release, wait) = std::sync::mpsc::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let commits = attempts.clone();
    tx.connection_mut()
        .sqlite()
        .lock_handle()
        .await?
        .set_commit_hook(move || {
            commits.fetch_add(1, Ordering::SeqCst);
            limit.cancel();
            wait.recv_timeout(Duration::from_secs(5)).is_ok()
        });
    let result = tx.commit().await;
    let _ = release.send(());
    assert!(matches!(result, Err(Error::CommitUnknown)));
    assert!(!ran.load(Ordering::SeqCst));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn sqlite_automatic_rollback_cannot_escape_the_transaction_lease() -> Result<()> {
    let (_root, pool) = open(1).await?;
    let mut tx = pool.begin_write().await?;
    query("CREATE TEMP TABLE marker(id INTEGER)")
        .execute(&mut tx)
        .await?;
    tx.commit().await?;

    let ran = Arc::new(AtomicBool::new(false));
    let mut tx = Transaction::begin(&pool, Default::default(), TxMode::Write, None).await?;
    let hook = ran.clone();
    tx.after_commit(move || hook.store(true, Ordering::SeqCst))?;
    query("INSERT INTO sample VALUES(1)")
        .execute(tx.connection_mut())
        .await?;
    let failure = query("INSERT OR ROLLBACK INTO sample VALUES(1)")
        .execute(tx.connection_mut())
        .await;
    assert!(matches!(stopped(failure), Error::Duplicate));
    let escaped = query("INSERT INTO sample VALUES(2)")
        .execute(tx.connection_mut())
        .await;
    assert!(matches!(stopped(escaped), Error::Storage));
    assert!(matches!(tx.commit().await, Err(Error::Storage)));
    assert!(!ran.load(Ordering::SeqCst));

    // The same physical connection must be usable after explicit and
    // implicit rollback. Its next lease gets a fresh hook and state.
    let marker = "SELECT COUNT(*) FROM sqlite_temp_master WHERE name='marker'";
    let mut tx = pool.begin_write().await?;
    assert_eq!(query_scalar::<i64>(marker).fetch_one(&mut tx).await?, 1);
    query("INSERT INTO sample VALUES(3)")
        .execute(&mut tx)
        .await?;
    drop(tx);
    let mut tx = pool.begin_write().await?;
    assert_eq!(query_scalar::<i64>(marker).fetch_one(&mut tx).await?, 1);
    assert_eq!(
        query_scalar::<i64>("SELECT COUNT(*) FROM sample")
            .fetch_one(&mut tx)
            .await?,
        0
    );
    query("INSERT INTO sample VALUES(4)")
        .execute(&mut tx)
        .await?;
    tx.commit().await?;
    assert_eq!(
        query_scalar::<i64>("SELECT id FROM sample")
            .fetch_one(&pool)
            .await?,
        4
    );

    // A dedicated migration lease is deliberately closed. The pool must
    // free its only slot and provide a clean replacement.
    let mut tx = pool.begin_write().await?;
    let Conn::Sqlite(lease) = &mut *tx else {
        return Err(Error::Internal);
    };
    assert_eq!(
        sqlx::query_scalar::<_, i64>(marker)
            .fetch_one(lease.maintenance()?)
            .await?,
        1
    );
    tx.rollback().await?;
    let mut tx = pool.begin_write().await?;
    assert_eq!(query_scalar::<i64>(marker).fetch_one(&mut tx).await?, 0);
    assert_eq!(
        query_scalar::<i64>("SELECT id FROM sample")
            .fetch_one(&mut tx)
            .await?,
        4
    );
    tx.commit().await?;
    pool.close().await;
    Ok(())
}
