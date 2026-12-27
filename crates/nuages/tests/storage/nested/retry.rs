use super::*;
use std::time::Duration;
use tokio::sync::Barrier;

// Both workers write their first row before requesting the other's row.
// The survivor must observe the victim's write rolled back. On replay the
// victim must read the survivor's committed state in its new transaction.
async fn pair(
    app: &Application,
    first: Key<Team>,
    second: Key<Team>,
    gate: &Arc<Barrier>,
    policy: Retry,
    log: &Log,
) -> Result<u32> {
    let mut tries = 0;
    let teams = Team::query();
    let gate = gate.clone();
    let log = log.clone();
    send(app.retry_transaction(policy, async move |tx| {
        tries += 1;
        note(tx, &log, "committed")?;
        let mut row = tx.lock(&teams, first).await?;
        row.name.push('!');
        tx.update(&teams, first, None, vec![Team::NAME.set(row.name)])
            .await?;
        if tries == 1 {
            gate.wait().await;
        }
        tx.savepoint(async |inner| {
            let mut row = inner.lock(&teams, second).await?;
            row.name.push('!');
            inner
                .update(&teams, second, None, vec![Team::NAME.set(row.name)])
                .await?;
            Ok(())
        })
        .await?;
        Ok(tries)
    }))
    .await
}

async fn deadlock(app: &Application, retries: u32) -> Result<()> {
    let mut tx = app.transaction().await?;
    let a = tx.insert(vec![Team::NAME.set("left".into())]).await?.id;
    let b = tx.insert(vec![Team::NAME.set("right".into())]).await?.id;
    tx.commit().await?;
    let log = Log::default();
    let gate = Arc::new(Barrier::new(2));
    let deadline = Deadline::after(Duration::from_secs(12))?;
    let policy = nuages::TransactionRetry::max_retries(retries)
        .deadline(&deadline)
        .delay(Duration::from_millis(1));
    let (left, right) = tokio::join!(
        pair(app, a, b, &gate, policy.clone(), &log),
        pair(app, b, a, &gate, policy, &log)
    );
    let suffix = if retries == 0 {
        assert!(matches!(
            (left, right),
            (Err(Error::Unavailable), Ok(1)) | (Ok(1), Err(Error::Unavailable))
        ));
        "!"
    } else {
        let mut calls = [left?, right?];
        calls.sort();
        assert_eq!(calls, [1, 2]);
        "!!"
    };
    assert_eq!(log.lock().unwrap().len(), suffix.len());
    let mut tx = app.snapshot().await?;
    let teams = Team::query();
    assert_eq!(tx.get(&teams, a).await?.name, format!("left{suffix}"));
    assert_eq!(tx.get(&teams, b).await?.name, format!("right{suffix}"));
    tx.commit().await
}

pub(super) async fn exercise(app: &Application, engine: &str) -> Result<()> {
    if engine != "sqlite" {
        deadlock(app, 0).await?;
        deadlock(app, 1).await?;
    }
    let log = Log::default();
    for error in [
        Error::Unavailable,
        Error::CommitUnknown,
        Error::StaleVersion,
        Error::Duplicate,
        Error::Conflict("sold_out"),
    ] {
        let code = error.code();
        let mut once = Some(error);
        let result = app
            .retry_transaction(Retry::new(2), async |tx| {
                note(tx, &log, "should not run")?;
                tx.insert(vec![Team::NAME.set("rejected".into())]).await?;
                Err::<(), _>(once.take().expect("non-replayable error retried"))
            })
            .await;
        assert_eq!(result.unwrap_err().code(), code);
    }
    assert!(log.lock().unwrap().is_empty());
    let mut tx = app.snapshot().await?;
    assert!(
        !tx.exists(&Team::filter(|t| t.name.eq("rejected".into())))
            .await?
    );
    tx.commit().await?;
    let budget = Deadline::cancellable();
    let result = app
        .retry_transaction(Retry::new(2).deadline(&budget), async |_| {
            budget.cancel();
            std::future::pending::<Result<()>>().await
        })
        .await;
    assert!(matches!(result, Err(Error::Cancelled)));
    Ok(())
}
