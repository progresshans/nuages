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
    let gate = gate.clone();
    let log = log.clone();
    send(app.scope(retry_atomic(policy, async move || {
        tries += 1;
        Transaction::with(async |tx| note(tx, &log, "committed")).await?;
        let mut row = Team::for_update().get(first).await?;
        row.name.push('!');
        Team::update(first, None, [Team::NAME.set(row.name)]).await?;
        if tries == 1 {
            gate.wait().await;
        }
        atomic(async {
            let mut row = Team::for_update().get(second).await?;
            row.name.push('!');
            Team::update(second, None, [Team::NAME.set(row.name)]).await?;
            Ok(())
        })
        .await?;
        Ok(tries)
    })))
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
    app.scope(async {
        let rolled_back = retry_atomic(Retry::new(2), async || {
            assert!(matches!(app.transaction().await, Err(Error::Schema(_))));
            assert!(matches!(
                retry_atomic(Retry::new(0), async || Ok(())).await,
                Err(Error::Schema(_))
            ));
            assert!(matches!(Actor::current(), Err(Error::Forbidden)));
            assert!(matches!(
                Command::with(async |_| Ok(())).await,
                Err(Error::Forbidden)
            ));
            Team::create_many(vec![vec![Team::NAME.set("rejected".into())]]).await?;
            Transaction::with(async |tx| {
                assert!(matches!(Team::count().await, Err(Error::Schema(_))));
                note(tx, &log, "discard")
            })
            .await?;
            Err::<(), _>(Error::Conflict("application"))
        })
        .await;
        assert!(matches!(rolled_back, Err(Error::Conflict("application"))));
        app.retry_transaction(Retry::new(1), async |tx| {
            assert!(matches!(Team::count().await, Err(Error::Schema(_))));
            assert!(!tx.exists(&Team::filter(|t| t.name.eq("rejected"))).await?);
            Ok(())
        })
        .await?;
        let budget = Deadline::cancellable();
        let result = retry_atomic(Retry::new(2).deadline(&budget), async || {
            Team::create([Team::NAME.set("rejected".into())]).await?;
            budget.cancel();
            std::future::pending::<Result<()>>().await
        })
        .await;
        assert!(matches!(result, Err(Error::Cancelled)));
        Ok(())
    })
    .await?;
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
    assert!(!tx.exists(&Team::filter(|t| t.name.eq("rejected"))).await?);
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
